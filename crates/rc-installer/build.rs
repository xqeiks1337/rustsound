use flate2::Compression;
use flate2::write::DeflateEncoder;
use std::io::Write;
use std::path::{Path, PathBuf};

fn main() {
    println!("cargo:rerun-if-env-changed=RUSTSOUND_PAYLOAD_PATH");
    println!("cargo:rerun-if-changed=../rc-app/assets/logo.ico");

    let manifest_dir = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").unwrap());
    let out_dir = PathBuf::from(std::env::var("OUT_DIR").unwrap());
    let payload_path = std::env::var("RUSTSOUND_PAYLOAD_PATH")
        .ok()
        .map(|p| {
            let p = PathBuf::from(p);
            assert!(
                p.is_file(),
                "RUSTSOUND_PAYLOAD_PATH does not point to an existing file: {}",
                p.display()
            );
            p
        });
    if std::env::var("PROFILE").as_deref() == Ok("release") {
        assert!(
            payload_path.is_some(),
            "Release Setup needs RUSTSOUND_PAYLOAD_PATH. Run build-v110.ps1 or scripts/build_installer.ps1 to build the app and then package it."
        );
    }

    let out_bin = out_dir.join("payload.bin");
    let out_meta = out_dir.join("payload_meta.rs");

    if let Some(src) = payload_path {
        println!("cargo:rerun-if-changed={}", src.display());
        let raw = std::fs::read(&src).expect("read rustsound.exe payload");
        let is_exe = raw.starts_with(b"MZ")
            && raw.get(60..64).is_some_and(|offset| {
                let offset = u32::from_le_bytes(offset.try_into().unwrap()) as usize;
                raw.get(offset..).is_some_and(|data| data.starts_with(b"PE\0\0"))
            });
        assert!(is_exe, "Setup payload must be a Windows executable: {}", src.display());
        let sha = sha256_hex(&raw);
        let mut enc = DeflateEncoder::new(Vec::with_capacity(raw.len() / 2), Compression::best());
        enc.write_all(&raw).expect("compress payload");
        let compressed = enc.finish().expect("finish deflate");
        std::fs::write(&out_bin, &compressed).expect("write payload.bin");

        let meta = format!(
            "pub const HAS_PAYLOAD: bool = true;\n\
             pub const PAYLOAD_SHA256: &str = \"{sha}\";\n\
             pub const PAYLOAD_RAW_SIZE: u64 = {};\n\
             pub const PAYLOAD_COMP_SIZE: u64 = {};\n",
            raw.len(),
            compressed.len()
        );
        std::fs::write(&out_meta, meta).expect("write payload_meta.rs");
    } else {
        std::fs::write(&out_bin, []).expect("write empty payload.bin");
        let meta = "pub const HAS_PAYLOAD: bool = false;\n\
                    pub const PAYLOAD_SHA256: &str = \"\";\n\
                    pub const PAYLOAD_RAW_SIZE: u64 = 0;\n\
                    pub const PAYLOAD_COMP_SIZE: u64 = 0;\n";
        std::fs::write(&out_meta, meta).expect("write payload_meta.rs");
    }

    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        let ico = manifest_dir.join("../rc-app/assets/logo.ico");
        if Path::new(&ico).exists() {
            let mut res = winresource::WindowsResource::new();
            res.set_icon(ico.to_str().unwrap_or("../rc-app/assets/logo.ico"));
            res.set("ProductName", "Rustsound Setup");
            res.set(
                "FileDescription",
                "Rustsound — Native SoundCloud Client Installer",
            );
            let _ = res.compile();
        }
    }
}

fn sha256_hex(data: &[u8]) -> String {
    const K: [u32; 64] = [
        0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4,
        0xab1c5ed5, 0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe,
        0x9bdc06a7, 0xc19bf174, 0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f,
        0x4a7484aa, 0x5cb0a9dc, 0x76f988da, 0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7,
        0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967, 0x27b70a85, 0x2e1b2138, 0x4d2c6dfc,
        0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85, 0xa2bfe8a1, 0xa81a664b,
        0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070, 0x19a4c116,
        0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
        0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7,
        0xc67178f2,
    ];
    let mut h: [u32; 8] = [
        0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab,
        0x5be0cd19,
    ];
    let bit_len = (data.len() as u64) * 8;
    let mut padded = data.to_vec();
    padded.push(0x80);
    while (padded.len() % 64) != 56 {
        padded.push(0);
    }
    padded.extend_from_slice(&bit_len.to_be_bytes());
    for chunk in padded.as_chunks::<64>().0 {
        let mut w = [0u32; 64];
        for i in 0..16 {
            w[i] = u32::from_be_bytes([
                chunk[4 * i],
                chunk[4 * i + 1],
                chunk[4 * i + 2],
                chunk[4 * i + 3],
            ]);
        }
        for i in 16..64 {
            let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
            let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16]
                .wrapping_add(s0)
                .wrapping_add(w[i - 7])
                .wrapping_add(s1);
        }
        let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut hh] = h;
        for i in 0..64 {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let ch = (e & f) ^ ((!e) & g);
            let t1 = hh
                .wrapping_add(s1)
                .wrapping_add(ch)
                .wrapping_add(K[i])
                .wrapping_add(w[i]);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let t2 = s0.wrapping_add(maj);
            hh = g;
            g = f;
            f = e;
            e = d.wrapping_add(t1);
            d = c;
            c = b;
            b = a;
            a = t1.wrapping_add(t2);
        }
        for (slot, val) in h.iter_mut().zip([a, b, c, d, e, f, g, hh]) {
            *slot = slot.wrapping_add(val);
        }
    }
    let mut out = String::with_capacity(64);
    for word in h {
        out.push_str(&format!("{word:08x}"));
    }
    out
}
