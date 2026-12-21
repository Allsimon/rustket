//! Encrypted file uploads and downloads (§3.8, §7.8).
//!
//! When a message is decrypted, the URLs of its encrypted attachments are
//! rewritten to `<absolute url>#rustket-e2e-<token>` and the file key is
//! recorded in the account's [`FileRegistry`] under the token. The token is
//! derived from the server, the room, the message and the attachment slot,
//! so one message can never replace the key another message registered for
//! the same upload. A download of a marked URL fetches the ciphertext and
//! decrypts it as it arrives ([`Decryptor`]: AES-256-CTR, 64-bit counter),
//! then checks `hashes.sha256`. One registry per account: two accounts of
//! one process never read each other's file keys.

use std::collections::HashMap;
use std::sync::{Mutex, MutexGuard, PoisonError};

use rocketchat::bound::text;
use rocketchat::e2e::{
    DecryptedMessage, E2eError, FileCipher, FileKey, FileMetadata, RoomKey, Sha256Hasher,
    random_upload_name,
};
use rocketchat::models::{FileInfo, FileItem, Message, MessageAttachment, UploadedFile};
use rocketchat::rest::{EncryptedMediaConfirm, ProgressFn, UploadSource};
use rocketchat::{RestClient, ServerUrl};

use super::{E2eApi, E2eManager, E2eManagerError, PreparedUpload, Result, blocking};
use crate::Workspace;

/// Starts the marker appended to the URLs of encrypted files.
pub const FRAGMENT: &str = "#rustket-e2e-";

/// Most files remembered per registry (oldest dropped first).
const MAX_FILES: usize = 4096;

/// A decrypted file name is cut to this many bytes, as the gate cuts a
/// file name the server sends (`FILE_INFO`, `FILE_ITEM`).
pub const FILE_NAME_BYTES: usize = 1024;

/// A type longer than this is not remembered with a file's key.
const MAX_MIME_BYTES: usize = 255;

/// The URL without the marker, if `url` is an encrypted file URL.
pub fn strip(url: &str) -> Option<&str> {
    url.rsplit_once(FRAGMENT).map(|(base, _)| base)
}

/// Whether `url` carries the encrypted-file marker.
pub fn is_marked(url: &str) -> bool {
    strip(url).is_some()
}

#[derive(Clone)]
struct Entry {
    /// The file URL without the marker.
    url: String,
    /// `encryption` and `hashes` only.
    keys: MessageAttachment,
    /// The decrypted type, when the payload named one.
    mime: Option<String>,
    seq: u64,
}

#[derive(Default)]
struct Registry {
    files: HashMap<String, Entry>,
    seq: u64,
    /// Entries were dropped since the shown messages were last re-marked.
    evicted: bool,
}

/// The file keys of one account's decrypted messages and files lists, by
/// the token of their marked URLs. Its lock is held only inside its own
/// methods (a leaf).
#[derive(Default)]
pub struct FileRegistry {
    inner: Mutex<Registry>,
}

/// Key material: never in a `Debug` output.
impl std::fmt::Debug for FileRegistry {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FileRegistry")
            .field("files", &self.lock().files.len())
            .finish_non_exhaustive()
    }
}

fn token(server: &ServerUrl, rid: &str, owner: &str, slot: usize) -> String {
    let mut h = Sha256Hasher::new();
    for part in [server.as_str(), rid, owner, &slot.to_string()] {
        h.update(part.as_bytes());
        h.update(&[0]);
    }
    let mut hex = h.finish_hex();
    hex.truncate(32);
    hex
}

/// What became of an entry of a files list ([`FileRegistry::process_file_items`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FileItemState {
    /// Not encrypted: left as the server sent it.
    Plain,
    /// Encrypted, its metadata decrypted: name, type and type group
    /// replaced, the download path marked.
    Decrypted,
    /// Encrypted and not readable here (no key, a failed decryption, or
    /// metadata the gate dropped as too large): name empty, no type, no
    /// path or URL (nothing to download). The caller words the name.
    Undecryptable,
}

impl FileRegistry {
    pub fn new() -> Self {
        Self::default()
    }

    fn lock(&self) -> MutexGuard<'_, Registry> {
        self.inner.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Records `keys` for `url` (any fragment dropped) in the slot `slot`
    /// of `owner` (a message or upload id) and returns the marked absolute
    /// URL.
    #[allow(clippy::too_many_arguments)]
    fn register(
        &self,
        server: &ServerUrl,
        rid: &str,
        owner: &str,
        slot: usize,
        url: &str,
        keys: &MessageAttachment,
        mime: Option<&str>,
    ) -> String {
        let abs = server.absolute(url);
        let abs = abs.split('#').next().unwrap_or_default().to_owned();
        let token = token(server, rid, owner, slot);
        let mime = mime
            .filter(|m| !m.is_empty() && m.len() <= MAX_MIME_BYTES)
            .map(str::to_owned);
        let mut reg = self.lock();
        reg.seq += 1;
        let seq = reg.seq;
        reg.files.insert(
            token.clone(),
            Entry {
                url: abs.clone(),
                keys: keys.clone(),
                mime,
                seq,
            },
        );
        if reg.files.len() > MAX_FILES {
            let mut by_age: Vec<(u64, String)> =
                reg.files.iter().map(|(k, e)| (e.seq, k.clone())).collect();
            by_age.sort();
            let excess = reg.files.len() - MAX_FILES;
            for (_, k) in by_age.into_iter().take(excess) {
                reg.files.remove(&k);
            }
            reg.evicted = true;
        }
        format!("{abs}{FRAGMENT}{token}")
    }

    /// Records the key of `a` (attachment `index` of the decrypted message
    /// `mid` in `rid`) and rewrites its file URLs to absolute marked URLs.
    /// Attachments without encryption are left alone. A URL that already
    /// carries a marker (from the payload) is re-marked for this message.
    pub fn mark_attachment(
        &self,
        a: &mut MessageAttachment,
        server: &ServerUrl,
        rid: &str,
        mid: &str,
        index: usize,
    ) {
        if a.e2e_encryption().is_none() {
            return;
        }
        if a.e2e_sha256().is_none() {
            tracing::warn!("encrypted attachment without hashes.sha256: not verified");
        }
        let keys = MessageAttachment {
            encryption: a.encryption.clone(),
            hashes: a.hashes.clone(),
            ..Default::default()
        };
        let types = [
            a.image_type.clone(),
            a.audio_type.clone(),
            a.video_type.clone(),
        ];
        for (n, field) in [
            &mut a.title_link,
            &mut a.image_url,
            &mut a.audio_url,
            &mut a.video_url,
        ]
        .into_iter()
        .enumerate()
        {
            let Some(u) = field.as_deref() else {
                continue;
            };
            let base = strip(u).unwrap_or(u);
            // The type of the field's own kind, else the first one named.
            let own = n.checked_sub(1).and_then(|i| types[i].as_deref());
            let mime = own.or_else(|| types.iter().flatten().next().map(String::as_str));
            *field = Some(self.register(server, rid, mid, index * 4 + n, base, &keys, mime));
        }
    }

    /// The key material of an encrypted file URL (with the marker).
    fn lookup(&self, url: &str) -> Option<Entry> {
        let (base, token) = url.rsplit_once(FRAGMENT)?;
        let reg = self.lock();
        let e = reg.files.get(token)?;
        (e.url == base).then(|| e.clone())
    }

    /// A decryptor for `url` if it is a known encrypted file URL. `None`
    /// for a marked URL whose key is not known: see [`Self::missing_key`].
    pub fn decryptor(&self, url: &str) -> Option<Decryptor> {
        Decryptor::from_attachment(&self.lookup(url)?.keys)
    }

    /// The decrypted type of the file of `url` (at most 255 bytes, as the
    /// payload named it: not checked), when the registry knows one.
    pub fn mime(&self, url: &str) -> Option<String> {
        self.lookup(url)?.mime
    }

    /// An encrypted URL could not be resolved: whether entries were evicted
    /// since the last call (the caller then marks the shown messages again,
    /// `Shown::forget_files`, and their keys come back).
    pub fn missing_key(&self) -> bool {
        std::mem::take(&mut self.lock().evicted)
    }

    /// Forgets every key (a sign-out, another user's workspace).
    pub fn clear(&self) {
        *self.lock() = Registry::default();
    }

    /// Decrypts the metadata (`content`) of the encrypted uploads in a files
    /// list (§7.7): name, type and type group are replaced and the download
    /// path is marked for decryption; a decrypted name is cut as the gate
    /// cuts a file name (1 KiB). Files that cannot be decrypted, and those
    /// whose metadata the gate dropped as too large, lose their name, type
    /// and addresses (nothing to download). One state per item, in order.
    pub fn process_file_items(
        &self,
        ws: &Workspace,
        server: &ServerUrl,
        rid: &str,
        items: &mut [FileItem],
    ) -> Vec<FileItemState> {
        let mgr = ws.e2e();
        let mut states = Vec::with_capacity(items.len());
        for f in items.iter_mut() {
            let content = f.content.take();
            if content.is_none() && !f.content_dropped {
                states.push(FileItemState::Plain);
                continue;
            }
            let meta =
                content.and_then(|c| mgr.and_then(|m| m.decrypt_file_metadata(rid, &c).ok()));
            let url = f.download_path().map(str::to_owned);
            match (meta, url) {
                (Some(meta), Some(url)) if meta.encryption.is_some() => {
                    let keys = MessageAttachment {
                        encryption: meta
                            .encryption
                            .as_ref()
                            .and_then(|e| serde_json::to_value(e).ok()),
                        hashes: meta
                            .hashes
                            .as_ref()
                            .and_then(|h| serde_json::to_value(h).ok()),
                        ..Default::default()
                    };
                    f.path = Some(self.register(
                        server,
                        rid,
                        &format!("upload:{}", f.id),
                        0,
                        &url,
                        &keys,
                        Some(meta.type_.as_str()),
                    ));
                    f.url = None;
                    f.name = meta.name;
                    if let Some(at) = text::label_cut_bytes(&f.name, FILE_NAME_BYTES) {
                        text::cut_owned(&mut f.name, at, Some(text::ELLIPSIS));
                    }
                    f.mime = Some(meta.type_).filter(|t| !t.is_empty());
                    f.type_group = Some(meta.type_group).filter(|t| !t.is_empty());
                    states.push(FileItemState::Decrypted);
                }
                _ => {
                    f.name = String::new();
                    f.mime = None;
                    f.type_group = None;
                    f.path = None;
                    f.url = None;
                    states.push(FileItemState::Undecryptable);
                }
            }
        }
        states
    }
}

/// Streaming decryption of a download (§3.8): feed the chunks in order, then
/// [`Decryptor::finish`] checks the plaintext hash. No `Debug`: it holds the
/// file key.
pub struct Decryptor {
    cipher: FileCipher,
    hasher: Sha256Hasher,
    expected: Option<String>,
}

impl Decryptor {
    /// A decryptor for the key and hash of `a` (`encryption`, `hashes`).
    pub fn from_attachment(a: &MessageAttachment) -> Option<Self> {
        let enc = a.e2e_encryption()?;
        let key = FileKey::from_attachment(&enc).ok()?;
        Some(Self {
            cipher: key.cipher(),
            hasher: Sha256Hasher::new(),
            expected: a.e2e_sha256().map(str::to_owned),
        })
    }

    /// Decrypts `chunk` into a new buffer.
    pub fn apply(&mut self, chunk: &[u8]) -> Vec<u8> {
        let mut out = chunk.to_vec();
        self.apply_in_place(&mut out);
        out
    }

    /// Decrypts `chunk` where it is.
    pub fn apply_in_place(&mut self, chunk: &mut [u8]) {
        self.cipher.apply(chunk);
        self.hasher.update(chunk);
    }

    /// Whether the decrypted bytes match `hashes.sha256` (true when the
    /// sender gave no hash).
    pub fn finish(self) -> bool {
        match self.expected {
            Some(e) => self.hasher.finish_hex().eq_ignore_ascii_case(&e),
            None => true,
        }
    }
}

/// Streaming encryption of a file for upload (§3.8, §7.8 steps 2–3): feed
/// the plaintext in order, then [`E2eManager::seal_upload`] makes the
/// upload's record. Each chunk is hashed (the plaintext's SHA-256) and
/// encrypted in place. No `Debug`: it holds the file key.
pub struct FileEncryptor {
    key: FileKey,
    cipher: FileCipher,
    hasher: Sha256Hasher,
    size: u64,
}

impl Default for FileEncryptor {
    fn default() -> Self {
        Self::new()
    }
}

impl FileEncryptor {
    /// A fresh random file key.
    pub fn new() -> Self {
        let key = FileKey::generate();
        Self {
            cipher: key.cipher(),
            key,
            hasher: Sha256Hasher::new(),
            size: 0,
        }
    }

    /// Hashes `chunk` (plaintext) and encrypts it in place.
    pub fn apply(&mut self, chunk: &mut [u8]) {
        self.hasher.update(chunk);
        self.cipher.apply(chunk);
        self.size += chunk.len() as u64;
    }

    /// Bytes fed so far.
    pub fn size(&self) -> u64 {
        self.size
    }

    /// The upload record of what was fed, its metadata encrypted with
    /// `room_key`; `encrypted` holds `data` (empty when the caller keeps the
    /// ciphertext elsewhere).
    fn seal(
        self,
        room_key: &RoomKey,
        name: &str,
        mime: &str,
        data: rocketchat::rest::Bytes,
    ) -> Result<PreparedUpload> {
        let sha256 = self.hasher.finish_hex();
        let metadata = FileMetadata::new(name, mime, self.key.to_attachment(), sha256);
        let file_content = room_key
            .encrypt_json(&serde_json::to_value(&metadata).map_err(E2eError::from)?)?
            .to_json();
        Ok(PreparedUpload {
            hashed_name: random_upload_name(),
            size: self.size,
            encrypted: data,
            key: self.key,
            metadata,
            file_content,
        })
    }
}

/// Hashes and encrypts a file in place (blocking).
pub(super) fn encrypt_file(
    room_key: &RoomKey,
    name: &str,
    mime: &str,
    mut data: Vec<u8>,
) -> Result<PreparedUpload> {
    let mut enc = FileEncryptor::new();
    for chunk in data.chunks_mut(FILE_CHUNK) {
        enc.apply(chunk);
    }
    enc.seal(room_key, name, mime, data.into())
}

impl<A: E2eApi> E2eManager<A> {
    /// The upload record of a file the caller encrypted with `enc` and keeps
    /// (its `encrypted` is empty): the metadata (`name`, `mime`, the file key
    /// and the plaintext's hash) encrypted with the room's current key.
    pub fn seal_upload(
        &self,
        rid: &str,
        enc: FileEncryptor,
        name: &str,
        mime: &str,
    ) -> Result<PreparedUpload> {
        let room_key = self.current_key(rid)?;
        enc.seal(&room_key, name, mime, rocketchat::rest::Bytes::new())
    }
}

/// Chunk size of in-memory file encryption/decryption.
const FILE_CHUNK: usize = 64 * 1024;

/// The decrypted payload of an upload message (web shape, §7.8 step 5).
pub fn upload_payload(
    upload: &PreparedUpload,
    uploaded: &UploadedFile,
    caption: &str,
    image_dimensions: Option<(u32, u32)>,
) -> DecryptedMessage {
    let meta = &upload.metadata;
    let mime = meta.type_.as_str();
    let format = std::path::Path::new(&meta.name)
        .extension()
        .and_then(|e| e.to_str())
        .map(str::to_uppercase)
        .unwrap_or_else(|| "file".to_owned());
    let mut att = MessageAttachment {
        title: Some(meta.name.clone()),
        kind: Some("file".into()),
        title_link: Some(uploaded.url.clone()),
        title_link_download: Some(true),
        file_id: Some(uploaded.id.clone()),
        encryption: serde_json::to_value(upload.key.to_attachment()).ok(),
        hashes: Some(
            serde_json::json!({ "sha256": meta.hashes.as_ref().map(|h| h.sha256.clone()).unwrap_or_default() }),
        ),
        ..Default::default()
    };
    match mime.split('/').next() {
        Some("image") => {
            att.image_url = Some(uploaded.url.clone());
            att.image_type = Some(mime.to_owned());
            att.image_size = Some(upload.size);
            att.image_dimensions = image_dimensions
                .map(|(width, height)| rocketchat::models::Dimensions { width, height });
        }
        Some("audio") => {
            att.audio_url = Some(uploaded.url.clone());
            att.audio_type = Some(mime.to_owned());
            att.audio_size = Some(upload.size);
        }
        Some("video") => {
            att.video_url = Some(uploaded.url.clone());
            att.video_type = Some(mime.to_owned());
            att.video_size = Some(upload.size);
        }
        _ => {
            att.size = Some(upload.size);
            att.format = Some(format.clone());
        }
    }
    let file = FileInfo {
        id: uploaded.id.clone(),
        name: meta.name.clone(),
        mime: Some(mime.to_owned()),
        size: Some(upload.size),
        format: Some(format),
        type_group: None,
    };
    DecryptedMessage {
        msg: Some(caption.to_owned()),
        attachments: Some(vec![att]),
        files: Some(vec![file.clone()]),
        file: Some(file),
        ..Default::default()
    }
}

/// The decrypted payload of an uploaded file's message (the alt text of an
/// image also on its attachment).
pub fn payload_for(
    prepared: &PreparedUpload,
    uploaded: &UploadedFile,
    caption: &str,
    dims: Option<(u32, u32)>,
) -> DecryptedMessage {
    let mut payload = upload_payload(prepared, uploaded, caption, dims);
    if let (Some(alt), Some(a)) = (
        prepared.metadata.alt_text.clone(),
        payload.attachments.as_mut().and_then(|a| a.first_mut()),
    ) && a.image_url.is_some()
    {
        a.image_alt = Some(alt);
    }
    payload
}

/// Bytes of [`placeholder`]'s address: more than the server's
/// `/file-upload/<id>/<name>` of a hashed name, so the size probe before the
/// upload does not under-count.
pub const PLACEHOLDER_URL_LEN: usize = 512;

/// A stand-in for the upload's record, at least as long as the real one, to
/// size the message before the file goes out.
pub fn placeholder(prepared: &PreparedUpload) -> UploadedFile {
    let id = "x".repeat(24);
    let mut url = format!("/file-upload/{id}/{}", prepared.hashed_name);
    if url.len() < PLACEHOLDER_URL_LEN {
        url.push_str(&"x".repeat(PLACEHOLDER_URL_LEN - url.len()));
    }
    UploadedFile { id, url }
}

/// Why an encrypted upload failed.
#[derive(Debug)]
pub enum UploadError {
    /// Encryption failed (no key, a stopped manager, a message too large).
    Encrypt(E2eManagerError),
    /// The metadata could not be serialized.
    Internal,
    /// The server's answer or the transport.
    Rest(rocketchat::Error),
}

/// Puts the alt text (`alt`, the description) into the upload's encrypted
/// metadata and refuses, before anything is uploaded, a message too large
/// to keep (a refused confirm would leave an unconfirmed file on the
/// server). The description travels only inside the ciphertext (§11.27).
pub fn finish_upload(
    mgr: &E2eManager,
    rid: &str,
    prepared: &mut PreparedUpload,
    alt: Option<String>,
    caption: &str,
    dims: Option<(u32, u32)>,
) -> std::result::Result<(), UploadError> {
    if let Some(alt) = alt.filter(|a| !a.trim().is_empty()) {
        prepared.metadata.alt_text = Some(alt);
        let meta = serde_json::to_value(&prepared.metadata).map_err(|_| UploadError::Internal)?;
        prepared.file_content = mgr
            .encrypt_value(rid, &meta)
            .map_err(UploadError::Encrypt)?;
    }
    mgr.encrypt_payload(
        rid,
        &payload_for(prepared, &placeholder(prepared), caption, dims),
    )
    .map_err(UploadError::Encrypt)?;
    Ok(())
}

/// Uploads the ciphertext of `prepared` from `source` under its random
/// name (`rooms.media` with the encrypted metadata, no type), then confirms
/// it as an encrypted message (`rooms.mediaConfirm` with `t: 'e2e'`, the
/// encrypted `content` and `fileContent`, never `description` or
/// `fileName`). The caption goes into the encrypted payload.
#[allow(clippy::too_many_arguments)]
pub async fn send_upload(
    mgr: &E2eManager,
    rest: &RestClient,
    rid: &str,
    tmid: Option<String>,
    prepared: &PreparedUpload,
    source: UploadSource,
    caption: &str,
    dims: Option<(u32, u32)>,
    progress: Option<ProgressFn>,
) -> std::result::Result<Message, UploadError> {
    let uploaded: UploadedFile = rest
        .e2e_upload_media(
            rid,
            prepared.hashed_name.clone(),
            source,
            &prepared.file_content,
            progress,
        )
        .await
        .map_err(UploadError::Rest)?;
    let content = mgr
        .encrypt_payload(rid, &payload_for(prepared, &uploaded, caption, dims))
        .map_err(UploadError::Encrypt)?;
    rest.e2e_confirm_media(
        rid,
        &uploaded.id,
        &EncryptedMediaConfirm {
            tmid,
            content,
            file_content: prepared.file_content.clone(),
        },
    )
    .await
    .map_err(UploadError::Rest)
}

/// Decrypts a downloaded encrypted file and verifies `hashes.sha256` (when the
/// attachment has one). **Blocking** (whole file, copied); prefer
/// [`decrypt_download_async`] outside tests.
pub fn decrypt_download(attachment: &MessageAttachment, ciphertext: &[u8]) -> Result<Vec<u8>> {
    decrypt_download_owned(attachment, ciphertext.to_vec())
}

/// [`decrypt_download`] on a blocking thread, decrypting `ciphertext` in place.
pub async fn decrypt_download_async(
    attachment: MessageAttachment,
    ciphertext: Vec<u8>,
) -> Result<Vec<u8>> {
    blocking(move || decrypt_download_owned(&attachment, ciphertext)).await?
}

fn decrypt_download_owned(attachment: &MessageAttachment, mut data: Vec<u8>) -> Result<Vec<u8>> {
    let enc = attachment
        .e2e_encryption()
        .ok_or(E2eError::Format("attachment has no encryption parameters"))?;
    let key = FileKey::from_attachment(&enc)?;
    let mut cipher = key.cipher();
    let mut hasher = Sha256Hasher::new();
    for chunk in data.chunks_mut(FILE_CHUNK) {
        cipher.apply(chunk);
        hasher.update(chunk);
    }
    if let Some(expected) = attachment.e2e_sha256()
        && !hasher.finish_hex().eq_ignore_ascii_case(expected)
    {
        return Err(E2eError::Format("file hash mismatch").into());
    }
    Ok(data)
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    fn encrypted_attachment(plain: &[u8]) -> (MessageAttachment, Vec<u8>) {
        let key = FileKey::generate();
        let mut data = plain.to_vec();
        key.apply(&mut data);
        let mut h = Sha256Hasher::new();
        h.update(plain);
        let a = MessageAttachment {
            title_link: Some("/file-upload/f1/abc".into()),
            image_url: Some("/file-upload/f1/abc".into()),
            image_type: Some("image/png".into()),
            encryption: serde_json::to_value(key.to_attachment()).ok(),
            hashes: Some(serde_json::json!({"sha256": h.finish_hex()})),
            ..Default::default()
        };
        (a, data)
    }

    /// Each registry knows only what it marked: the same message marked in
    /// one account is unknown to another; tokens and the URL check as on
    /// the desktop; the type is kept beside the key.
    #[test]
    fn registries_are_per_account() {
        let server = ServerUrl::parse("http://localhost:3000").unwrap();
        let (one, two) = (FileRegistry::new(), FileRegistry::new());
        let (mut a, cipher) = encrypted_attachment(b"hello encrypted world");
        one.mark_attachment(&mut a, &server, "r", "m1", 0);
        let url = a.image_url.clone().unwrap();
        assert!(url.starts_with("http://localhost:3000/file-upload/f1/abc#rustket-e2e-"));
        assert!(two.decryptor(&url).is_none());
        assert_eq!(one.mime(&url).as_deref(), Some("image/png"));
        let mut d = one.decryptor(&url).unwrap();
        let mut data = cipher.clone();
        let (x, y) = data.split_at_mut(5);
        d.apply_in_place(x);
        d.apply_in_place(y);
        assert_eq!(data, b"hello encrypted world");
        assert!(d.finish());
        let token = url.rsplit_once(FRAGMENT).unwrap().1;
        assert!(
            one.decryptor(&format!("http://localhost:3000/other{FRAGMENT}{token}"))
                .is_none()
        );
        assert!(!one.missing_key());
        one.clear();
        assert!(one.decryptor(&url).is_none());
        assert!(!format!("{one:?}").contains(token));
    }

    /// Past the limit the oldest keys go and the next miss says so once.
    #[test]
    fn eviction_is_reported_once() {
        let server = ServerUrl::parse("http://localhost:3000").unwrap();
        let reg = FileRegistry::new();
        let (a, _) = encrypted_attachment(b"x");
        let mut first = String::new();
        for i in 0..=MAX_FILES {
            let mut a = a.clone();
            a.image_url = None;
            reg.mark_attachment(&mut a, &server, "r", &format!("m{i}"), 0);
            if i == 0 {
                first = a.title_link.unwrap();
            }
        }
        assert!(reg.decryptor(&first).is_none());
        assert!(reg.missing_key());
        assert!(!reg.missing_key());
    }

    /// The streaming encryptor and the one-shot path agree with the
    /// decryptor: the plaintext comes back and its hash matches.
    #[test]
    fn streamed_encryption_decrypts() {
        let plain: Vec<u8> = (0..200_000u32).map(|i| (i % 251) as u8).collect();
        let mut enc = FileEncryptor::new();
        let mut data = plain.clone();
        for chunk in data.chunks_mut(7_000) {
            enc.apply(chunk);
        }
        assert_eq!(enc.size(), plain.len() as u64);
        let room_key = RoomKey::generate();
        let p = enc
            .seal(&room_key, "a.bin", "application/x-test", Default::default())
            .unwrap();
        assert!(p.encrypted.is_empty());
        let a = MessageAttachment {
            encryption: serde_json::to_value(p.key.to_attachment()).ok(),
            hashes: Some(serde_json::json!({"sha256": p.metadata.hashes.unwrap().sha256})),
            ..Default::default()
        };
        assert_eq!(decrypt_download(&a, &data).unwrap(), plain);
        let mut d = Decryptor::from_attachment(&a).unwrap();
        for chunk in data.chunks_mut(4_096) {
            d.apply_in_place(chunk);
        }
        assert!(d.finish());
        assert_eq!(data, plain);
    }
}
