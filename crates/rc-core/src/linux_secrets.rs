//! Linux secret protection: Freedesktop Secret Service (`org.freedesktop.secrets`) with
//! automatic fallback to an owner-only (`0600`) local key file, encrypting every payload
//! with `ring::aead::CHACHA20_POLY1305` and random 96-bit nonces.

use crate::dpapi::SecretBackendKind;
use anyhow::{Context, Result, anyhow, ensure};
use ring::aead::{Aad, CHACHA20_POLY1305, LessSafeKey, NONCE_LEN, Nonce, UnboundKey};
use ring::rand::{SecureRandom, SystemRandom};
use std::collections::HashMap;
use std::io::Write;
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::time::Duration;
use zbus::zvariant::{OwnedObjectPath, OwnedValue, Value};

const PREFIX_SECRET_SVC: &[u8] = b"RSAEAD_SVC1\0";
const PREFIX_KEYFILE: &[u8] = b"RSAEAD_KEY1\0";
const AAD_BYTES: &[u8] = b"Rustsound.Linux.SecretStore.v1";
const KEY_LEN: usize = 32;
const DBUS_TIMEOUT: Duration = Duration::from_millis(1500);

const SERVICE_NAME: &str = "org.freedesktop.secrets";
const SERVICE_PATH: &str = "/org/freedesktop/secrets";
const DEFAULT_COLLECTION_ALIAS: &str = "/org/freedesktop/secrets/aliases/default";
const IFACE_SERVICE: &str = "org.freedesktop.Secret.Service";
const IFACE_COLLECTION: &str = "org.freedesktop.Secret.Collection";
const IFACE_ITEM: &str = "org.freedesktop.Secret.Item";
const IFACE_SESSION: &str = "org.freedesktop.Secret.Session";

#[derive(Clone)]
struct CachedKey {
    kind: SecretBackendKind,
    key: [u8; KEY_LEN],
}

static ACTIVE_KEY: OnceLock<CachedKey> = OnceLock::new();
static ACTIVE_KEY_INIT: parking_lot::Mutex<()> = parking_lot::Mutex::new(());
static SECRET_SVC_KEY: OnceLock<Option<[u8; KEY_LEN]>> = OnceLock::new();

pub fn active_backend() -> SecretBackendKind {
    match resolve_active_key() {
        Ok(k) => k.kind,
        Err(_) => SecretBackendKind::Unavailable,
    }
}

fn default_keyfile_path() -> Result<PathBuf> {
    let exe_dir = std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(|d| d.to_path_buf()))
        .unwrap_or_else(|| PathBuf::from("."));
    let is_system_install = exe_dir.starts_with("/usr")
        || exe_dir.starts_with("/opt")
        || exe_dir.starts_with("/var");
    if !is_system_install && exe_dir.join("portable.flag").exists() {
        return Ok(exe_dir.join("data").join("vault.key"));
    }
    let base = dirs::data_local_dir()
        .or_else(dirs::config_dir)
        .context("Не удалось определить XDG_DATA_HOME для vault.key")?;
    Ok(base.join("Rustsound").join("vault.key"))
}

fn resolve_active_key() -> Result<CachedKey> {
    if let Some(k) = ACTIVE_KEY.get() {
        return Ok(k.clone());
    }
    let _init_guard = ACTIVE_KEY_INIT.lock();
    if let Some(k) = ACTIVE_KEY.get() {
        return Ok(k.clone());
    }
    let chosen = match try_load_or_create_secret_service_key() {
        Some(key) => CachedKey {
            kind: SecretBackendKind::FreedesktopSecretService,
            key,
        },
        None => {
            tracing::info!(
                "Secret Service unavailable or locked; falling back to local 0600 AEAD key file"
            );
            let path = default_keyfile_path()?;
            let key = load_or_create_keyfile_at(&path)?;
            CachedKey {
                kind: SecretBackendKind::LocalKeyFile,
                key,
            }
        }
    };
    let _ = ACTIVE_KEY.set(chosen.clone());
    Ok(chosen)
}

fn try_load_or_create_secret_service_key() -> Option<[u8; KEY_LEN]> {
    if let Some(cached) = SECRET_SVC_KEY.get() {
        return *cached;
    }
    let fetched = std::thread::Builder::new()
        .name("rc-secret-svc".into())
        .spawn(|| {
            let rt = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .ok()?;
            rt.block_on(async {
                tokio::time::timeout(DBUS_TIMEOUT, secret_service_roundtrip(true))
                    .await
                    .ok()
                    .flatten()
            })
        })
        .ok()
        .and_then(|h| h.join().ok())
        .flatten();
    let _ = SECRET_SVC_KEY.set(fetched);
    fetched
}

fn try_load_existing_secret_service_key() -> Option<[u8; KEY_LEN]> {
    if let Some(cached) = SECRET_SVC_KEY.get()
        && cached.is_some()
    {
        return *cached;
    }
    std::thread::Builder::new()
        .name("rc-secret-svc-read".into())
        .spawn(|| {
            let rt = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .ok()?;
            rt.block_on(async {
                tokio::time::timeout(DBUS_TIMEOUT, secret_service_roundtrip(false))
                    .await
                    .ok()
                    .flatten()
            })
        })
        .ok()
        .and_then(|h| h.join().ok())
        .flatten()
}

async fn secret_service_roundtrip(create_if_missing: bool) -> Option<[u8; KEY_LEN]> {
    let conn = zbus::Connection::session().await.ok()?;
    let open_reply = conn
        .call_method(
            Some(SERVICE_NAME),
            SERVICE_PATH,
            Some(IFACE_SERVICE),
            "OpenSession",
            &("plain", Value::from("")),
        )
        .await
        .ok()?;
    let (_output, session_path): (OwnedValue, OwnedObjectPath) =
        open_reply.body().deserialize().ok()?;

    let result = secret_service_with_session(&conn, &session_path, create_if_missing).await;

    let _ = conn
        .call_method(
            Some(SERVICE_NAME),
            session_path.as_str(),
            Some(IFACE_SESSION),
            "Close",
            &(),
        )
        .await;
    result
}

async fn secret_service_with_session(
    conn: &zbus::Connection,
    session_path: &OwnedObjectPath,
    create_if_missing: bool,
) -> Option<[u8; KEY_LEN]> {
    let mut attrs: HashMap<&str, &str> = HashMap::new();
    attrs.insert("application", "rustsound");
    attrs.insert("kind", "vault-key-v1");

    let search_reply = conn
        .call_method(
            Some(SERVICE_NAME),
            SERVICE_PATH,
            Some(IFACE_SERVICE),
            "SearchItems",
            &(attrs,),
        )
        .await
        .ok()?;
    let (unlocked, locked): (Vec<OwnedObjectPath>, Vec<OwnedObjectPath>) =
        search_reply.body().deserialize().ok()?;

    let existing_path = if let Some(p) = unlocked.into_iter().next() {
        Some(p)
    } else if let Some(locked_item) = locked.into_iter().next() {
        // Attempt non-interactive unlock only (if a prompt is required, fall back immediately).
        let unlock_reply = conn
            .call_method(
                Some(SERVICE_NAME),
                SERVICE_PATH,
                Some(IFACE_SERVICE),
                "Unlock",
                &(vec![locked_item.clone()],),
            )
            .await
            .ok()?;
        let (now_unlocked, prompt): (Vec<OwnedObjectPath>, OwnedObjectPath) =
            unlock_reply.body().deserialize().ok()?;
        if prompt.as_str() != "/" {
            return None;
        }
        now_unlocked.into_iter().next()
    } else {
        None
    };

    if let Some(item_path) = existing_path {
        let secret_reply = conn
            .call_method(
                Some(SERVICE_NAME),
                item_path.as_str(),
                Some(IFACE_ITEM),
                "GetSecret",
                &(session_path.clone(),),
            )
            .await
            .ok()?;
        let (_sess, _params, secret_bytes, _ctype): (OwnedObjectPath, Vec<u8>, Vec<u8>, String) =
            secret_reply.body().deserialize().ok()?;
        if secret_bytes.len() == KEY_LEN {
            let mut key = [0u8; KEY_LEN];
            key.copy_from_slice(&secret_bytes);
            return Some(key);
        }
        return None;
    }

    if !create_if_missing {
        return None;
    }

    // Ensure default collection is accessible without interactive password prompt.
    let mut new_key = [0u8; KEY_LEN];
    SystemRandom::new().fill(&mut new_key).ok()?;

    let attr_map: HashMap<String, String> = [
        ("application".to_string(), "rustsound".to_string()),
        ("kind".to_string(), "vault-key-v1".to_string()),
    ]
    .into_iter()
    .collect();
    let mut props: HashMap<&str, Value<'_>> = HashMap::new();
    props.insert(
        "org.freedesktop.Secret.Item.Label",
        Value::from("Rustsound Vault Key"),
    );
    props.insert(
        "org.freedesktop.Secret.Item.Attributes",
        Value::Dict(zbus::zvariant::Dict::from(attr_map)),
    );
    let secret_struct: (OwnedObjectPath, Vec<u8>, Vec<u8>, &str) = (
        session_path.clone(),
        Vec::new(),
        new_key.to_vec(),
        "application/octet-stream",
    );

    let create_reply = conn
        .call_method(
            Some(SERVICE_NAME),
            DEFAULT_COLLECTION_ALIAS,
            Some(IFACE_COLLECTION),
            "CreateItem",
            &(props, secret_struct, true),
        )
        .await
        .ok()?;
    let (item_path, prompt): (OwnedObjectPath, OwnedObjectPath) =
        create_reply.body().deserialize().ok()?;
    if prompt.as_str() != "/" || item_path.as_str() == "/" {
        return None;
    }
    Some(new_key)
}

fn ensure_private_dir(dir: &Path) -> Result<()> {
    let uid = unsafe { libc::geteuid() };
    if !dir.exists() {
        std::fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(dir)?;
    }
    let meta = std::fs::symlink_metadata(dir)?;
    ensure!(
        meta.is_dir() && !meta.file_type().is_symlink(),
        "Каталог хранения ключа не является обычной директорией"
    );
    ensure!(meta.uid() == uid, "Неверный владелец каталога хранения ключа");
    if meta.permissions().mode() & 0o077 != 0 {
        std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))?;
    }
    Ok(())
}

pub fn load_or_create_keyfile_at(path: &Path) -> Result<[u8; KEY_LEN]> {
    let uid = unsafe { libc::geteuid() };
    if let Some(parent) = path.parent() {
        ensure_private_dir(parent)?;
    }
    if path.exists() {
        let meta = std::fs::symlink_metadata(path)?;
        ensure!(
            meta.is_file() && !meta.file_type().is_symlink(),
            "vault.key не является обычным файлом"
        );
        ensure!(meta.uid() == uid, "Неверный владелец vault.key");
        if meta.permissions().mode() & 0o077 != 0 {
            let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600));
        }
        let bytes = std::fs::read(path)?;
        ensure!(
            bytes.len() == KEY_LEN,
            "Повреждённый vault.key (ожидалось 32 байта)"
        );
        let mut key = [0u8; KEY_LEN];
        key.copy_from_slice(&bytes);
        return Ok(key);
    }

    let mut key = [0u8; KEY_LEN];
    SystemRandom::new()
        .fill(&mut key)
        .map_err(|_| anyhow!("Не удалось сгенерировать криптографический ключ"))?;

    let mut nonce = [0u8; 8];
    SystemRandom::new()
        .fill(&mut nonce)
        .map_err(|_| anyhow!("Не удалось сгенерировать имя временного файла"))?;
    let suffix: String = nonce.iter().map(|b| format!("{b:02x}")).collect();
    let tmp_path = path.with_extension(format!("key.tmp.{}.{suffix}", std::process::id()));
    let write_res = (|| -> Result<()> {
        let mut f = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&tmp_path)?;
        f.write_all(&key)?;
        f.sync_all()?;
        drop(f);
        std::fs::set_permissions(&tmp_path, std::fs::Permissions::from_mode(0o600))?;
        std::fs::rename(&tmp_path, path)?;
        Ok(())
    })();
    if write_res.is_err() {
        let _ = std::fs::remove_file(&tmp_path);
    }
    write_res?;
    Ok(key)
}

fn load_existing_keyfile_at(path: &Path) -> Result<[u8; KEY_LEN]> {
    let uid = unsafe { libc::geteuid() };
    let meta = std::fs::symlink_metadata(path)?;
    ensure!(
        meta.is_file() && !meta.file_type().is_symlink() && meta.uid() == uid,
        "Недоступный или небезопасный vault.key"
    );
    let bytes = std::fs::read(path)?;
    ensure!(bytes.len() == KEY_LEN, "Некорректная длина vault.key");
    let mut key = [0u8; KEY_LEN];
    key.copy_from_slice(&bytes);
    Ok(key)
}

pub fn encrypt_with_key(prefix: &[u8], key_bytes: &[u8; KEY_LEN], plain: &[u8]) -> Result<Vec<u8>> {
    let unbound = UnboundKey::new(&CHACHA20_POLY1305, key_bytes)
        .map_err(|_| anyhow!("Не удалось инициализировать ключ ChaCha20-Poly1305"))?;
    let key = LessSafeKey::new(unbound);
    let mut nonce_bytes = [0u8; NONCE_LEN];
    SystemRandom::new()
        .fill(&mut nonce_bytes)
        .map_err(|_| anyhow!("Не удалось сгенерировать nonce"))?;
    let nonce = Nonce::assume_unique_for_key(nonce_bytes);
    let mut in_out = plain.to_vec();
    key.seal_in_place_append_tag(nonce, Aad::from(AAD_BYTES), &mut in_out)
        .map_err(|_| anyhow!("Ошибка шифрования AEAD"))?;

    let mut out = Vec::with_capacity(prefix.len() + NONCE_LEN + in_out.len());
    out.extend_from_slice(prefix);
    out.extend_from_slice(&nonce_bytes);
    out.extend_from_slice(&in_out);
    Ok(out)
}

pub fn decrypt_with_key(key_bytes: &[u8; KEY_LEN], body: &[u8]) -> Result<Vec<u8>> {
    ensure!(body.len() >= NONCE_LEN + 16, "Слишком короткий шифртекст");
    let (nonce_slice, ct_slice) = body.split_at(NONCE_LEN);
    let nonce = Nonce::try_assume_unique_for_key(nonce_slice)
        .map_err(|_| anyhow!("Некорректный nonce"))?;
    let unbound = UnboundKey::new(&CHACHA20_POLY1305, key_bytes)
        .map_err(|_| anyhow!("Не удалось инициализировать ключ ChaCha20-Poly1305"))?;
    let key = LessSafeKey::new(unbound);
    let mut buf = ct_slice.to_vec();
    let plain = key
        .open_in_place(nonce, Aad::from(AAD_BYTES), &mut buf)
        .map_err(|_| anyhow!("Не удалось расшифровать секрет (ключ не совпадает или данные повреждены)"))?;
    Ok(plain.to_vec())
}

pub fn protect_bytes(plain: &[u8]) -> Result<Vec<u8>> {
    if plain.is_empty() {
        return Ok(Vec::new());
    }
    let active = resolve_active_key()?;
    let prefix = match active.kind {
        SecretBackendKind::FreedesktopSecretService => PREFIX_SECRET_SVC,
        _ => PREFIX_KEYFILE,
    };
    encrypt_with_key(prefix, &active.key, plain)
}

pub fn unprotect_bytes(cipher: &[u8]) -> Result<Vec<u8>> {
    if cipher.is_empty() {
        return Ok(Vec::new());
    }
    if let Some(body) = cipher.strip_prefix(PREFIX_SECRET_SVC) {
        let key = try_load_existing_secret_service_key()
            .context("Freedesktop Secret Service недоступен для расшифровки сохранённой сессии")?;
        return decrypt_with_key(&key, body);
    }
    if let Some(body) = cipher.strip_prefix(PREFIX_KEYFILE) {
        let path = default_keyfile_path()?;
        let key = load_existing_keyfile_at(&path)?;
        return decrypt_with_key(&key, body);
    }
    Err(anyhow!(
        "Неизвестный формат зашифрованных данных (ожидался RSAEAD_SVC1 или RSAEAD_KEY1)"
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keyfile_roundtrip_and_permissions_0600() {
        let dir = std::env::temp_dir().join(format!(
            "rustsound-linux-secrets-test-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        let key_path = dir.join("vault.key");
        let k1 = load_or_create_keyfile_at(&key_path).unwrap();
        let k2 = load_or_create_keyfile_at(&key_path).unwrap();
        assert_eq!(k1, k2);

        let mode = std::fs::metadata(&key_path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600, "vault.key must have 0600 permissions");

        let secret = b"2-123456-78901234-secret-token";
        let ct = encrypt_with_key(PREFIX_KEYFILE, &k1, secret).unwrap();
        assert_ne!(&ct[..], secret);
        let pt = decrypt_with_key(&k1, ct.strip_prefix(PREFIX_KEYFILE).unwrap()).unwrap();
        assert_eq!(pt, secret);

        // Tampered ciphertext must be rejected.
        let mut tampered = ct.clone();
        let last = tampered.len() - 1;
        tampered[last] ^= 0x01;
        assert!(decrypt_with_key(&k1, tampered.strip_prefix(PREFIX_KEYFILE).unwrap()).is_err());

        // Wrong key must be rejected.
        let wrong_key = [0x42u8; KEY_LEN];
        assert!(decrypt_with_key(&wrong_key, ct.strip_prefix(PREFIX_KEYFILE).unwrap()).is_err());

        let _ = std::fs::remove_dir_all(&dir);
    }
}
