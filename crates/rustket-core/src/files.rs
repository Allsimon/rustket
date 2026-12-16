//! Files: the rule that makes a file name from message content safe to show
//! and to create in a directory (downloads, save dialogs), a file's type from
//! its name, and the server's rules for an upload.

use rocketchat::models::RoomType;

use crate::settings::Settings;
use crate::workspace::Workspace;

/// Invisible formatting characters: bidi marks, embeddings, overrides and
/// isolates (which can show `invoice\u{202E}fdp.sh` as `invoicehs.pdf`),
/// zero-width characters and every other Unicode format (Cf) character,
/// plus the line and paragraph separators (Zl, Zp), U+180E, U+2065 and the
/// whole tag block (including its unassigned code points).
fn is_format_char(c: char) -> bool {
    use unicode_properties::{GeneralCategory, UnicodeGeneralCategory};
    matches!(
        c.general_category(),
        GeneralCategory::Format
            | GeneralCategory::LineSeparator
            | GeneralCategory::ParagraphSeparator
    ) || matches!(c, '\u{180E}' | '\u{2065}' | '\u{E0000}'..='\u{E007F}')
}

/// A file name safe to create in a directory and to show in a file dialog:
/// no separators, no leading dots, no control or invisible formatting
/// characters.
pub fn safe_file_name(name: &str) -> String {
    let cleaned: String = name
        .chars()
        .filter(|c| !is_format_char(*c))
        .map(|c| {
            if c == '/' || c == '\\' || c.is_control() {
                '_'
            } else {
                c
            }
        })
        .collect();
    let cleaned = cleaned.trim().trim_start_matches('.').to_owned();
    if cleaned.is_empty() {
        "download".to_owned()
    } else {
        cleaned.chars().take(200).collect()
    }
}

/// MIME type from the file extension (`application/octet-stream` otherwise).
pub fn mime_for(name: &str) -> &'static str {
    let ext = name
        .rsplit_once('.')
        .map(|(_, e)| e.to_ascii_lowercase())
        .unwrap_or_default();
    match ext.as_str() {
        "png" => "image/png",
        "jpg" | "jpeg" | "jfif" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "bmp" => "image/bmp",
        "svg" => "image/svg+xml",
        "ico" => "image/x-icon",
        "tif" | "tiff" => "image/tiff",
        "heic" => "image/heic",
        "avif" => "image/avif",
        "mp4" | "m4v" => "video/mp4",
        "webm" => "video/webm",
        "mov" => "video/quicktime",
        "mkv" => "video/x-matroska",
        "avi" => "video/x-msvideo",
        "mp3" => "audio/mpeg",
        "ogg" | "oga" | "opus" => "audio/ogg",
        "wav" => "audio/wav",
        "m4a" => "audio/mp4",
        "flac" => "audio/flac",
        "pdf" => "application/pdf",
        "txt" | "log" => "text/plain",
        "md" => "text/markdown",
        "csv" => "text/csv",
        "html" | "htm" => "text/html",
        "json" => "application/json",
        "xml" => "application/xml",
        "zip" => "application/zip",
        "gz" | "tgz" => "application/gzip",
        "tar" => "application/x-tar",
        "7z" => "application/x-7z-compressed",
        "rar" => "application/vnd.rar",
        "doc" => "application/msword",
        "docx" => "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
        "xls" => "application/vnd.ms-excel",
        "xlsx" => "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
        "ppt" => "application/vnd.ms-powerpoint",
        "pptx" => "application/vnd.openxmlformats-officedocument.presentationml.presentation",
        "odt" => "application/vnd.oasis.opendocument.text",
        "ods" => "application/vnd.oasis.opendocument.spreadsheet",
        _ => "application/octet-stream",
    }
}

/// Why the server's settings refuse a file ([`upload_block`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UploadBlock {
    /// Uploads are off (`FileUpload_Enabled`).
    Disabled,
    /// The file is empty.
    Empty,
    /// The file is larger than `FileUpload_MaxFileSize` (`max` bytes).
    TooLarge { max: u64 },
    /// The type is not accepted (`FileUpload_MediaTypeWhiteList`,
    /// `FileUpload_MediaTypeBlackList`).
    TypeNotAllowed,
}

/// Why a file of type `mime` and `size` bytes cannot be uploaded according
/// to the server settings (Rocket.Chat's `fileUploadIsValidContentType`,
/// `FileUpload_MaxFileSize`); `None` when it can.
pub fn upload_block(settings: &Settings, mime: &str, size: u64) -> Option<UploadBlock> {
    if !settings.file_upload_enabled() {
        return Some(UploadBlock::Disabled);
    }
    if size == 0 {
        return Some(UploadBlock::Empty);
    }
    if let Some(max) = settings.file_upload_max_size()
        && size > max
    {
        return Some(UploadBlock::TooLarge { max });
    }
    if !settings.is_upload_type_allowed(mime) {
        return Some(UploadBlock::TypeNotAllowed);
    }
    None
}

/// Whether the server takes no uploads in room `rid` because it is a direct
/// message and `FileUpload_Enabled_Direct` is off (the server's
/// `error-direct-message-file-upload-not-allowed`). A room the workspace
/// does not know is not taken for a direct message.
pub fn direct_uploads_off(ws: &Workspace, rid: &str) -> bool {
    !ws.settings().file_upload_direct_enabled()
        && ws
            .room(rid)
            .is_some_and(|e| e.room_type() == RoomType::Direct)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn file_names() {
        assert_eq!(safe_file_name("report.pdf"), "report.pdf");
        assert_eq!(safe_file_name("../../etc/passwd"), "_.._etc_passwd");
        assert_eq!(safe_file_name(".hidden"), "hidden");
        assert_eq!(safe_file_name("  "), "download");
        assert_eq!(safe_file_name("a\nb"), "a_b");
        // Bidi overrides would show `invoice\u{202E}fdp.desktop` as a PDF.
        assert_eq!(
            safe_file_name("invoice\u{202E}fdp.desktop"),
            "invoicefdp.desktop"
        );
        for c in [
            '\u{202A}',
            '\u{202B}',
            '\u{202C}',
            '\u{202D}',
            '\u{2066}',
            '\u{2067}',
            '\u{2068}',
            '\u{2069}',
            '\u{200E}',
            '\u{200F}',
            '\u{061C}',
            '\u{200B}',
            '\u{FEFF}',
            '\u{E0041}',
            '\u{2028}',
            '\u{2029}',
            '\u{0600}',
            '\u{06DD}',
            '\u{070F}',
            '\u{08E2}',
            '\u{110BD}',
            '\u{13430}',
            '\u{1BCA0}',
            '\u{1D173}',
            '\u{00AD}',
        ] {
            assert_eq!(safe_file_name(&format!("a{c}b.txt")), "ab.txt", "{c:?}");
        }
        assert_eq!(safe_file_name("\u{202E}.\u{202E}hidden"), "hidden");
        assert_eq!(safe_file_name("отчёт.pdf"), "отчёт.pdf");
    }

    fn settings(pairs: &[(&str, serde_json::Value)]) -> Settings {
        let mut s = Settings::new();
        for (k, v) in pairs {
            s.set_value(*k, v.clone());
        }
        s
    }

    #[test]
    fn upload_blocks_follow_the_settings() {
        use serde_json::json;
        let s = settings(&[]);
        assert_eq!(upload_block(&s, "image/png", 10), None);
        assert_eq!(
            upload_block(&s, "image/svg+xml", 10),
            Some(UploadBlock::TypeNotAllowed)
        );
        assert_eq!(upload_block(&s, "image/png", 0), Some(UploadBlock::Empty));
        assert_eq!(
            upload_block(&s, "image/png", 200 * 1024 * 1024),
            Some(UploadBlock::TooLarge { max: 104_857_600 })
        );
        let s = settings(&[("FileUpload_Enabled", json!(false))]);
        assert_eq!(
            upload_block(&s, "image/png", 0),
            Some(UploadBlock::Disabled)
        );
        let s = settings(&[
            ("FileUpload_MaxFileSize", json!(-1)),
            (
                "FileUpload_MediaTypeWhiteList",
                json!("image/*,application/pdf"),
            ),
        ]);
        assert_eq!(upload_block(&s, "image/jpeg", u64::MAX / 2), None);
        assert_eq!(
            upload_block(&s, "text/plain", 5),
            Some(UploadBlock::TypeNotAllowed)
        );
        assert_eq!(mime_for("a.PNG"), "image/png");
        assert_eq!(mime_for("archive.tar.gz"), "application/gzip");
        assert_eq!(mime_for("noext"), "application/octet-stream");
    }

    #[test]
    fn direct_messages_follow_their_setting() {
        use crate::test_util::sub;
        use crate::workspace::Change;
        use rocketchat::models::Setting;
        let mut ws = Workspace::new();
        ws.apply_subscription(Change::Inserted, sub("d1", "bob", RoomType::Direct));
        ws.apply_subscription(Change::Inserted, sub("c1", "room", RoomType::Channel));
        assert!(!direct_uploads_off(&ws, "d1"));
        ws.apply_setting(
            Change::Updated,
            Setting {
                id: "FileUpload_Enabled_Direct".into(),
                value: serde_json::json!(false),
                ..Default::default()
            },
        );
        assert!(direct_uploads_off(&ws, "d1"));
        assert!(!direct_uploads_off(&ws, "c1"));
        assert!(!direct_uploads_off(&ws, "unknown"));
    }
}
