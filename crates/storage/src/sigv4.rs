//! AWS Signature Version 4 (used by S3, Cloudflare R2, MinIO, ...).

use chyabrung_core::time::Timestamp;
use hmac::{Hmac, Mac};
use percent_encoding::{utf8_percent_encode, AsciiSet, NON_ALPHANUMERIC};
use sha2::{Digest, Sha256};

/// Characters left unencoded by SigV4: `A-Z a-z 0-9 - _ . ~`.
const UNRESERVED: &AsciiSet = &NON_ALPHANUMERIC.remove(b'-').remove(b'_').remove(b'.').remove(b'~');

/// URI-encode a value (encodes `/`).
pub fn uri_encode(s: &str) -> String {
    utf8_percent_encode(s, UNRESERVED).to_string()
}

/// URI-encode a path, keeping `/` separators.
pub fn encode_path(path: &str) -> String {
    path.split('/').map(uri_encode).collect::<Vec<_>>().join("/")
}

/// Hex SHA-256.
pub fn sha256_hex(data: &[u8]) -> String {
    hex::encode(Sha256::digest(data))
}

pub(crate) fn hmac(key: &[u8], data: &[u8]) -> Vec<u8> {
    match Hmac::<Sha256>::new_from_slice(key) {
        Ok(mut m) => {
            m.update(data);
            m.finalize().into_bytes().to_vec()
        }
        Err(_) => Vec::new(),
    }
}

/// Signing credentials.
#[derive(Clone)]
pub struct Credentials {
    /// Access key id.
    pub access_key: String,
    /// Secret access key.
    pub secret_key: String,
    /// Region (`auto` for R2).
    pub region: String,
    /// Service (`s3`).
    pub service: String,
    /// Session token of temporary (role) credentials.
    pub token: Option<String>,
}

impl std::fmt::Debug for Credentials {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Credentials").field("access_key", &self.access_key).field("region", &self.region).finish()
    }
}

impl Credentials {
    fn signing_key(&self, date: &str) -> Vec<u8> {
        let k = hmac(format!("AWS4{}", self.secret_key).as_bytes(), date.as_bytes());
        let k = hmac(&k, self.region.as_bytes());
        let k = hmac(&k, self.service.as_bytes());
        hmac(&k, b"aws4_request")
    }
    fn scope(&self, date: &str) -> String {
        format!("{date}/{}/{}/aws4_request", self.region, self.service)
    }
}

fn canonical_query(query: &[(String, String)]) -> String {
    let mut q: Vec<(String, String)> = query.iter().map(|(k, v)| (uri_encode(k), uri_encode(v))).collect();
    q.sort();
    q.into_iter().map(|(k, v)| format!("{k}={v}")).collect::<Vec<_>>().join("&")
}

/// Compute the signature for a request.
///
/// `headers` must include `host` and every header to sign (e.g. `x-amz-date`,
/// `x-amz-content-sha256`). Returns `(signature, signed_headers)`.
pub fn signature(
    creds: &Credentials,
    method: &str,
    encoded_path: &str,
    query: &[(String, String)],
    headers: &[(String, String)],
    payload_hash: &str,
    at: Timestamp,
) -> (String, String) {
    let mut h: Vec<(String, String)> =
        headers.iter().map(|(k, v)| (k.to_ascii_lowercase(), v.split_whitespace().collect::<Vec<_>>().join(" "))).collect();
    h.sort();
    let canonical_headers: String = h.iter().map(|(k, v)| format!("{k}:{v}\n")).collect();
    let signed_headers = h.iter().map(|(k, _)| k.as_str()).collect::<Vec<_>>().join(";");
    let canonical_request = format!(
        "{method}\n{encoded_path}\n{}\n{canonical_headers}\n{signed_headers}\n{payload_hash}",
        canonical_query(query)
    );
    let amz_date = at.format("%Y%m%dT%H%M%SZ");
    let date = at.format("%Y%m%d");
    let string_to_sign = format!(
        "AWS4-HMAC-SHA256\n{amz_date}\n{}\n{}",
        creds.scope(&date),
        sha256_hex(canonical_request.as_bytes())
    );
    let sig = hex::encode(hmac(&creds.signing_key(&date), string_to_sign.as_bytes()));
    (sig, signed_headers)
}

/// Build the `Authorization` header value.
pub fn authorization(
    creds: &Credentials,
    method: &str,
    encoded_path: &str,
    query: &[(String, String)],
    headers: &[(String, String)],
    payload_hash: &str,
    at: Timestamp,
) -> String {
    let (sig, signed) = signature(creds, method, encoded_path, query, headers, payload_hash, at);
    let date = at.format("%Y%m%d");
    format!(
        "AWS4-HMAC-SHA256 Credential={}/{},SignedHeaders={signed},Signature={sig}",
        creds.access_key,
        creds.scope(&date)
    )
}

/// Build presigned query parameters (including `X-Amz-Signature`), with
/// `extra` ones. `headers` must include `host`; the request has to send all
/// of them as they are here.
pub fn presign_query(
    creds: &Credentials,
    method: &str,
    encoded_path: &str,
    extra: Vec<(String, String)>,
    headers: &[(String, String)],
    expires_secs: u64,
    at: Timestamp,
) -> Vec<(String, String)> {
    let date = at.format("%Y%m%d");
    let mut names: Vec<String> = headers.iter().map(|(k, _)| k.to_ascii_lowercase()).collect();
    names.sort();
    let mut q = extra;
    q.extend([
        ("X-Amz-Algorithm".to_string(), "AWS4-HMAC-SHA256".to_string()),
        ("X-Amz-Credential".to_string(), format!("{}/{}", creds.access_key, creds.scope(&date))),
        ("X-Amz-Date".to_string(), at.format("%Y%m%dT%H%M%SZ")),
        ("X-Amz-Expires".to_string(), expires_secs.to_string()),
        ("X-Amz-SignedHeaders".to_string(), names.join(";")),
    ]);
    if let Some(t) = &creds.token {
        q.push(("X-Amz-Security-Token".to_string(), t.clone()));
    }
    let (sig, _) = signature(
        creds,
        method,
        encoded_path,
        &q,
        headers,
        "UNSIGNED-PAYLOAD",
        at,
    );
    q.push(("X-Amz-Signature".to_string(), sig));
    q
}

/// Encode query pairs into a string.
pub fn encode_query(q: &[(String, String)]) -> String {
    q.iter().map(|(k, v)| format!("{}={}", uri_encode(k), uri_encode(v))).collect::<Vec<_>>().join("&")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn creds() -> Credentials {
        Credentials {
            access_key: "AKIAIOSFODNN7EXAMPLE".into(),
            secret_key: "wJalrXUtnFEMI/K7MDENG/bPxRfiCYEXAMPLEKEY".into(),
            region: "us-east-1".into(),
            service: "s3".into(),
            token: None,
        }
    }

    fn at() -> Timestamp {
        "2013-05-24T00:00:00Z".parse().unwrap()
    }

    /// AWS documentation example: "GET Object" with a Range header.
    #[test]
    fn aws_get_object_vector() {
        let empty = "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855";
        let headers = vec![
            ("host".to_string(), "examplebucket.s3.amazonaws.com".to_string()),
            ("range".to_string(), "bytes=0-9".to_string()),
            ("x-amz-content-sha256".to_string(), empty.to_string()),
            ("x-amz-date".to_string(), "20130524T000000Z".to_string()),
        ];
        let (sig, signed) = signature(&creds(), "GET", "/test.txt", &[], &headers, empty, at());
        assert_eq!(signed, "host;range;x-amz-content-sha256;x-amz-date");
        assert_eq!(sig, "f0e8bdb87c964420e857bd35b5d6ed310bd44f0170aba48dd91039c6036bdb41");
    }

    /// AWS documentation example: presigned URL valid for 86400 seconds.
    #[test]
    fn aws_presign_vector() {
        let host = [("host".to_string(), "examplebucket.s3.amazonaws.com".to_string())];
        let q = presign_query(&creds(), "GET", "/test.txt", Vec::new(), &host, 86400, at());
        let sig = q.iter().find(|(k, _)| k == "X-Amz-Signature").map(|(_, v)| v.as_str());
        assert_eq!(sig, Some("aeeed9bbccd4d02ee5c0109b86d86835f995330da4c265957d157751f604d404"));
    }

    #[test]
    fn encoding() {
        assert_eq!(encode_path("/a b/c+d.txt"), "/a%20b/c%2Bd.txt");
        assert_eq!(uri_encode("a/b"), "a%2Fb");
    }
}
