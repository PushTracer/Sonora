use url::Url;

pub const MIXIN_KEY_ENC_TAB: [usize; 64] = [
    46, 47, 18, 2, 53, 8, 23, 32, 15, 50, 10, 31, 58, 3, 45, 35, 27, 43, 5, 49, 33, 9, 42, 19, 29,
    28, 14, 39, 12, 38, 41, 13, 37, 48, 7, 16, 24, 55, 40, 61, 26, 17, 0, 1, 60, 51, 30, 4, 22, 25,
    54, 21, 56, 59, 6, 63, 57, 62, 11, 36, 20, 34, 44, 52,
];

/// Extract the WBI key filename (without `.png` extension) from `img_url` / `sub_url`.
pub fn extract_key_from_url(raw_url: &str) -> Option<String> {
    let parsed = Url::parse(raw_url).ok();
    let filename = match parsed {
        Some(ref u) => u.path_segments()?.next_back()?,
        None => raw_url.rsplit('/').next()?,
    };
    let stem = filename
        .split('?')
        .next()?
        .rsplit_once('.')
        .map(|(s, _)| s)
        .unwrap_or(filename);
    if stem.is_empty() {
        None
    } else {
        Some(stem.to_string())
    }
}

/// Compute the 32-character WBI `mixin_key`.
pub fn get_mixin_key(img_key: &str, sub_key: &str) -> String {
    let raw = format!("{img_key}{sub_key}");
    let bytes = raw.as_bytes();
    MIXIN_KEY_ENC_TAB
        .iter()
        .take(32)
        .filter_map(|&idx| bytes.get(idx).map(|&b| b as char))
        .collect()
}

/// Append `wts` and `w_rid` signature parameters following Bilibili's WBI spec.
pub fn sign_wbi_params(
    mut params: Vec<(String, String)>,
    img_key: &str,
    sub_key: &str,
    unix_secs: u64,
) -> Vec<(String, String)> {
    let mixin_key = get_mixin_key(img_key, sub_key);
    params.push(("wts".to_string(), unix_secs.to_string()));
    params.sort_by(|a, b| a.0.cmp(&b.0));

    let query = params
        .iter()
        .map(|(k, v)| {
            let clean_v: String = v
                .chars()
                .filter(|c| !matches!(c, '!' | '\'' | '(' | ')' | '*'))
                .collect();
            format!(
                "{}={}",
                urlencoding::encode(k),
                urlencoding::encode(&clean_v)
            )
        })
        .collect::<Vec<_>>()
        .join("&");

    let digest = md5::compute(format!("{query}{mixin_key}"));
    params.push(("w_rid".to_string(), format!("{digest:x}")));
    params
}

/// Sign and encode WBI params directly into a query string matching the exact hash input order.
pub fn encode_signed_wbi_query(
    params: Vec<(String, String)>,
    img_key: &str,
    sub_key: &str,
    unix_secs: u64,
) -> String {
    let signed = sign_wbi_params(params, img_key, sub_key, unix_secs);
    signed
        .iter()
        .map(|(k, v)| {
            let clean_v: String = v
                .chars()
                .filter(|c| !matches!(c, '!' | '\'' | '(' | ')' | '*'))
                .collect();
            format!(
                "{}={}",
                urlencoding::encode(k),
                urlencoding::encode(&clean_v)
            )
        })
        .collect::<Vec<_>>()
        .join("&")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extract_key_strips_path_and_extension() {
        assert_eq!(
            extract_key_from_url(
                "https://i0.hdslb.com/bfs/wbi/7cd084941338484aae1ad9425b84077c.png"
            ),
            Some("7cd084941338484aae1ad9425b84077c".into())
        );
        assert_eq!(
            extract_key_from_url(
                "https://i0.hdslb.com/bfs/wbi/4932caff0ff746eab6f01bf08b70ac45.png"
            ),
            Some("4932caff0ff746eab6f01bf08b70ac45".into())
        );
    }

    #[test]
    fn wbi_mixin_key_and_signature_match_fixed_vector() {
        // Known Bilibili community documentation vector:
        let img_key = "7cd084941338484aae1ad9425b84077c";
        let sub_key = "4932caff0ff746eab6f01bf08b70ac45";
        let mixin = get_mixin_key(img_key, sub_key);
        assert_eq!(mixin, "ea1db124af3c7062474693fa704f4ff8");

        let params = vec![
            ("foo".to_string(), "114".to_string()),
            ("bar".to_string(), "514".to_string()),
            ("baz".to_string(), "1919810".to_string()),
        ];
        let signed = sign_wbi_params(params, img_key, sub_key, 1702204169);
        let w_rid = signed
            .iter()
            .find(|(k, _)| k == "w_rid")
            .map(|(_, v)| v.as_str())
            .unwrap();
        assert_eq!(w_rid, "6149fdadf571698ca7e6a567265cd0ee");
    }

    #[test]
    fn wbi_strips_disallowed_punctuation_before_hashing() {
        let img_key = "7cd084941338484aae1ad9425b84077c";
        let sub_key = "4932caff0ff746eab6f01bf08b70ac45";
        let with_punct = sign_wbi_params(
            vec![("q".into(), "test!'()*".into())],
            img_key,
            sub_key,
            1702204169,
        );
        let clean = sign_wbi_params(
            vec![("q".into(), "test".into())],
            img_key,
            sub_key,
            1702204169,
        );
        let rid1 = with_punct
            .iter()
            .find(|(k, _)| k == "w_rid")
            .unwrap()
            .1
            .clone();
        let rid2 = clean.iter().find(|(k, _)| k == "w_rid").unwrap().1.clone();
        assert_eq!(rid1, rid2);
    }
}
