/// Focused text input identifier for keyboard typing, Backspace, Paste (Ctrl+V), and Enter commit.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ActiveTextField {
    #[default]
    None,
    Search,
    AuthToken,
    ProxyUrl,
    RelayUrl,
    NewPlaylistTitle,
    LikesFilter,
    PlaylistFilter,
    CommentDraft,
    ImportUrl,
    ImportName,
    CommandPalette,
}

/// Applies a single GPUI keystroke to a mutable String buffer.
/// Returns `true` if the buffer changed.
pub fn apply_key_to_buffer(
    buf: &mut String,
    key: &str,
    key_char: Option<&str>,
    ctrl: bool,
    clipboard_text: Option<&str>,
) -> bool {
    if ctrl {
        if key.eq_ignore_ascii_case("v")
            && let Some(paste) = clipboard_text
        {
            let clean = paste.replace(['\r', '\n'], " ");
            buf.push_str(&clean);
            return !clean.is_empty();
        }
        if key.eq_ignore_ascii_case("u") || key.eq_ignore_ascii_case("a") {
            return false;
        }
        if key.eq_ignore_ascii_case("backspace") {
            let trimmed_len = buf.trim_end().len();
            if let Some(pos) = buf[..trimmed_len].rfind(' ') {
                buf.truncate(pos);
            } else {
                buf.clear();
            }
            return true;
        }
        return false;
    }

    match key {
        "backspace" => buf.pop().is_some(),
        "space" => {
            buf.push(' ');
            true
        }
        _ => {
            if let Some(ch) = key_char
                && !ch.is_empty()
                && !ch.chars().all(char::is_control)
            {
                buf.push_str(ch);
                return true;
            }
            false
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_input_typing_backspace_and_paste() {
        let mut s = String::new();
        assert!(apply_key_to_buffer(&mut s, "a", Some("a"), false, None));
        assert!(apply_key_to_buffer(&mut s, "space", Some(" "), false, None));
        assert!(apply_key_to_buffer(&mut s, "v", None, true, Some("socks5://127.0.0.1:1080\n")));
        assert_eq!(s, "a socks5://127.0.0.1:1080 ");
        assert!(apply_key_to_buffer(&mut s, "backspace", None, false, None));
        assert_eq!(s, "a socks5://127.0.0.1:1080");
    }
}
