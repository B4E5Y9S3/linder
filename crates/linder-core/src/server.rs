// SPDX-License-Identifier: GPL-3.0-or-later
//! Addresses of network servers, and the list of those used lately (D-065).

/// The kinds of address that can be connected to (through gvfs).
const SCHEMES: [&str; 7] = ["smb", "sftp", "ftp", "ftps", "dav", "davs", "nfs"];

/// How many addresses are remembered.
pub const RECENT: usize = 10;

/// Why text is not an address to connect to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AddressError {
    /// Not a server address at all; it may be a path.
    NotAServer,
    /// A Windows share needs its name: `smb://server/share`.
    NeedsShare,
}

/// The address meant by `text`, without any password in it: passwords are asked for, and never
/// written down by Linder.
pub fn parse_address(text: &str) -> Result<String, AddressError> {
    let (scheme, rest) = text
        .trim()
        .split_once("://")
        .ok_or(AddressError::NotAServer)?;
    let scheme = scheme.to_ascii_lowercase();
    if !SCHEMES.contains(&scheme.as_str()) {
        return Err(AddressError::NotAServer);
    }
    let (authority, path) = rest.split_at(rest.find('/').unwrap_or(rest.len()));
    let (user, host) = match authority.rsplit_once('@') {
        Some((user, host)) => (Some(user.split(':').next().unwrap_or_default()), host),
        None => (None, authority),
    };
    if host.is_empty() {
        return Err(AddressError::NotAServer);
    }
    if scheme == "smb" && path.trim_matches('/').is_empty() {
        return Err(AddressError::NeedsShare);
    }
    let user = user.map(|u| format!("{u}@")).unwrap_or_default();
    Ok(format!("{scheme}://{user}{host}{path}"))
}

/// Puts `address` at the front of the recent ones.
pub fn remember(recent: &mut Vec<String>, address: &str) {
    recent.retain(|r| r != address);
    recent.insert(0, address.to_owned());
    recent.truncate(RECENT);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn addresses_are_recognised_and_passwords_dropped() {
        for (text, address) in [
            ("sftp://nas/home", "sftp://nas/home"),
            (" SMB://me:secret@nas/photos ", "smb://me@nas/photos"),
            ("ftp://u:p@ss@host:2121", "ftp://u@host:2121"),
            ("davs://cloud.example/dav", "davs://cloud.example/dav"),
        ] {
            assert_eq!(parse_address(text).as_deref(), Ok(address), "{text}");
        }
        for text in ["/home/x", "file:///tmp", "http://x", "sftp://", "nas"] {
            assert_eq!(parse_address(text), Err(AddressError::NotAServer), "{text}");
        }
        for text in ["smb://nas", "smb://nas/"] {
            assert_eq!(parse_address(text), Err(AddressError::NeedsShare));
        }
    }

    #[test]
    fn the_latest_address_comes_first_and_only_once() {
        let mut recent = Vec::new();
        for n in 0..RECENT + 3 {
            remember(&mut recent, &format!("ftp://{n}"));
        }
        remember(&mut recent, "ftp://5");
        assert_eq!(recent.len(), RECENT);
        assert_eq!(recent[0], "ftp://5");
        assert_eq!(recent.iter().filter(|r| *r == "ftp://5").count(), 1);
    }
}
