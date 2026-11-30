use crate::{
    parse_http_url, parse_http_url_with_http, public_origin_from, s3_presign_endpoint_from,
};

#[test]
fn hosted_service_urls_require_tls_but_loopback_development_stays_available() {
    assert!(parse_http_url("DENJU_PUBLIC_URL", "https://registry.example.com").is_ok());
    assert!(parse_http_url("DENJU_S3_ENDPOINT", "http://127.0.0.1:53900").is_ok());
    assert!(parse_http_url("DENJU_S3_ENDPOINT", "http://[::1]:53900").is_ok());
    assert!(parse_http_url("DENJU_PUBLIC_URL", "http://registry.example.com").is_err());
    assert!(parse_http_url("DENJU_S3_ENDPOINT", "http://garage:3900").is_err());
    assert!(parse_http_url_with_http("DENJU_S3_ENDPOINT", "http://garage:3900", true).is_ok());
    assert!(
        parse_http_url(
            "DENJU_S3_ENDPOINT",
            "https://user:secret@objects.example.com"
        )
        .is_err()
    );
}

#[test]
fn client_facing_s3_presign_origin_is_explicit_for_private_http_backends() {
    let internal = url::Url::parse("http://garage:3900").unwrap();
    assert!(s3_presign_endpoint_from(&internal, None).is_err());
    assert_eq!(
        s3_presign_endpoint_from(&internal, Some("http://127.0.0.1:53900"))
            .unwrap()
            .as_str(),
        "http://127.0.0.1:53900/"
    );
    assert!(s3_presign_endpoint_from(&internal, Some("http://objects.example.com")).is_err());

    let hosted = url::Url::parse("https://account.r2.cloudflarestorage.com").unwrap();
    assert_eq!(s3_presign_endpoint_from(&hosted, None).unwrap(), hosted);
}

#[test]
fn explicit_public_origin_wins_and_vercel_preview_origin_is_derived_safely() {
    assert_eq!(
        public_origin_from(
            Some("https://registry.denju.ashray.xyz"),
            Some("preview.example.vercel.app")
        )
        .unwrap()
        .as_str(),
        "https://registry.denju.ashray.xyz/"
    );
    assert_eq!(
        public_origin_from(None, Some("preview.example.vercel.app"))
            .unwrap()
            .as_str(),
        "https://preview.example.vercel.app/"
    );
    assert!(public_origin_from(None, Some("http://bad.example.com")).is_err());
    assert!(public_origin_from(None, None).is_err());
}
