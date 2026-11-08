//! Unbrowse fork: the secrets the CLI's servers hand out (the stream token, the dashboard's loopback cookie, the inspect
//! token) and the checks a request is held to before one of them counts.
//!
//! A loopback port has no file permissions, and Origin, Host and Referer are whatever a client writes, so none of them
//! tells the owner from another local account or a page the browser was steered to. Only a secret the owner was handed
//! does. Everything here is a leaf: no server depends on another server for it.

/// 32 random bytes as hex.
pub(crate) fn new_secret() -> String {
    let mut bytes = [0u8; 32];
    getrandom::getrandom(&mut bytes).expect("the OS random source is available");
    hex::encode(bytes)
}

/// Whether `value` has the shape `new_secret` gives: what a secret read back from a file must look like.
pub(crate) fn is_secret(value: &str) -> bool {
    value.len() == 64 && value.bytes().all(|byte| byte.is_ascii_hexdigit())
}

/// Compares in time that depends only on the lengths, so a wrong guess says nothing about how close it came.
pub(crate) fn constant_time_eq(expected: &str, provided: &str) -> bool {
    if expected.len() != provided.len() {
        return false;
    }
    expected
        .bytes()
        .zip(provided.bytes())
        .fold(0u8, |difference, (left, right)| difference | (left ^ right))
        == 0
}

/// Whether a request presents `expected`, as `Authorization: Bearer <token>` or, for browser WebSocket clients that
/// cannot set headers, as the `token` query parameter.
pub(crate) fn presents_token(authorization: Option<&str>, query: Option<&str>, expected: &str) -> bool {
    let bearer = authorization
        .and_then(|value| value.trim().strip_prefix("Bearer "))
        .map(str::trim);
    if bearer.is_some_and(|provided| constant_time_eq(expected, provided)) {
        return true;
    }
    query.is_some_and(|query| {
        url::form_urlencoded::parse(query.as_bytes())
            .any(|(name, value)| name == "token" && constant_time_eq(expected, &value))
    })
}

/// Whether `path` is exactly `<prefix><token>`.
pub(crate) fn path_carries_token(path: &str, prefix: &str, token: &str) -> bool {
    path.strip_prefix(prefix)
        .is_some_and(|provided| constant_time_eq(token, provided))
}

/// A target split into its path and its query.
pub(crate) fn split_target(target: &str) -> (&str, Option<&str>) {
    match target.split_once('?') {
        Some((path, query)) => (path, Some(query)),
        None => (target, None),
    }
}

/// Writes a secret to `path`, readable by its owner alone. An earlier file goes first, so one another account created
/// is never reused with its permissions.
pub(crate) fn write_secret_file(path: &std::path::Path, secret: &str) -> std::io::Result<()> {
    use std::io::Write as _;
    match std::fs::remove_file(path) {
        Ok(()) => {}
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
        Err(err) => return Err(err),
    }
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    options.open(path)?.write_all(secret.as_bytes())
}

/// Reads back a secret `write_secret_file` wrote, if the file holds one.
pub(crate) fn read_secret_file(path: &std::path::Path) -> Option<String> {
    let secret = std::fs::read_to_string(path).ok()?;
    let secret = secret.trim();
    is_secret(secret).then(|| secret.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_token_is_presented_only_exactly() {
        let token = "e".repeat(64);
        assert!(presents_token(Some(&format!("Bearer {token}")), None, &token));
        assert!(presents_token(None, Some(&format!("maxFps=5&token={token}")), &token));
        assert!(!presents_token(None, None, &token));
        assert!(!presents_token(Some(&token), None, &token));
        assert!(!presents_token(Some(&format!("Bearer {token}0")), None, &token));
        assert!(!presents_token(None, Some("token="), &token));
    }

    #[test]
    fn a_path_carries_only_its_own_token() {
        let token = "a".repeat(64);
        assert!(path_carries_token(&format!("/ws/{token}"), "/ws/", &token));
        assert!(path_carries_token(&format!("/{token}"), "/", &token));
        assert!(!path_carries_token("/ws", "/ws/", &token));
        assert!(!path_carries_token("/ws/", "/ws/", &token));
        assert!(!path_carries_token(&format!("/ws/{}", "b".repeat(64)), "/ws/", &token));
        assert!(!path_carries_token(&format!("/ws/{token}0"), "/ws/", &token));
    }

    #[cfg(unix)]
    #[test]
    fn a_secret_file_is_readable_by_the_owner_alone() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("s.stream-token");
        std::fs::write(&path, "planted").unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).unwrap();

        let secret = new_secret();
        write_secret_file(&path, &secret).unwrap();
        let mode = std::fs::metadata(&path).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
        assert_eq!(read_secret_file(&path), Some(secret));

        std::fs::write(&path, "not a secret").unwrap();
        assert_eq!(read_secret_file(&path), None, "a file that holds no secret gives none");
    }
}
