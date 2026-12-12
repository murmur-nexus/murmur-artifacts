//! Read-only Google Calendar access — the calendars a token sees, the single events of one
//! calendar in a time range, and one event — packaged as a `wasm32-wasip2` component exporting
//! `murmur:tool/run` (world `tool`) and importing no `murmur:*` interface.
//!
//! The tool never holds, reads or refreshes the OAuth access token. Its bundled `murmur.yaml`
//! declares only how Google takes a token (the `upstream_auth:` scheme); the operator binds the
//! token's name and the upstream on this tool's entry as `gateway:` and lists the name under the
//! capsule's `control.secrets`; a controller supplies the value to the running capsule with
//! `mur control secret`; and the runtime, the only party holding both, attaches the header to
//! the one request the tool sends to the address in [`GATEWAY_ENDPOINT_ENV`]. Every size- and
//! privacy-bearing lever is the operator's, in the entry's `config:` block.
//!
//! Everything below this file is free of `cfg(target_arch)` so `cargo test` exercises it
//! natively: the configuration, the gateway endpoint, the current time and the transport all
//! arrive as parameters, so nothing but the adapter here reads the environment, the clock or
//! speaks `wasi:http`.

pub mod config;
pub mod input;
pub mod ops;
pub mod render;
pub mod request;

/// Guest environment variable the runtime delivers this artifact's `config:` block in,
/// compact JSON, read off this artifact's own grant and no other's.
///
/// It is runtime-owned: the runtime injects it ahead of the manifest's
/// `capabilities.env.allow` allowlist and the allowlist builder skips the name, so no host
/// value can reach the guest under it and no capability declares it. An artifact entry with
/// no `config:` key gets no variable at all, which this tool reads as "defaults in use".
pub const ARTIFACT_CONFIG_ENV: &str = "MURMUR_ARTIFACT_CONFIG";

/// Guest environment variable naming the credential gateway: `http://127.0.0.1:9` plus the
/// path of the entry's `gateway.endpoint`, without a trailing `/`.
///
/// The runtime sets it only when this tool's entry binds `gateway:`, and it carries an
/// address, never a token: the runtime attaches the token to requests sent to that address.
/// Absent, it is `gateway_missing` — there is no fallback destination.
pub const GATEWAY_ENDPOINT_ENV: &str = "MURMUR_GATEWAY_ENDPOINT";

// The operator-facing text of the `gateway_missing`, credential-in-config and expired-token
// messages, which show the operator what to write. Each is assembled with `concat!` because
// the source tests in `mod tests` forbid the Google host and the token's variable name
// anywhere in the source: the only destination the tool addresses is `GATEWAY_ENDPOINT_ENV`,
// and it reads no token. These strings are shown, never read or dialled.

/// The endpoint the operator writes as `gateway.endpoint`.
pub(crate) const SUGGESTED_ENDPOINT: &str = concat!("https://www.", "googleapis", ".com");
/// The `${NAME}` reference the operator writes as `gateway.api_key`.
pub(crate) const SUGGESTED_KEY_REFERENCE: &str = concat!("${", "GOOGLE_", "CALENDAR_", "TOKEN}");
/// The name the operator lists under `control.secrets` and the controller supplies.
pub(crate) const SUGGESTED_CREDENTIAL: &str = concat!("GOOGLE_", "CALENDAR_", "TOKEN");
/// The one OAuth scope the token must grant.
pub(crate) const REQUIRED_SCOPE: &str =
    concat!("https://www.", "googleapis", ".com/auth/calendar.readonly");

#[cfg(target_arch = "wasm32")]
mod wasm_tool {
    wit_bindgen::generate!({
        path: "../../wit/guest",
        world: "tool",
        generate_all,
    });

    use std::time::Duration;

    use exports::murmur::tool::run::{Guest, Status, ToolInput, ToolResult};
    use wasip2::http::types::{
        ErrorCode, Fields, FutureIncomingResponse, IncomingBody, IncomingResponse, Method,
        OutgoingBody, OutgoingRequest, RequestOptions, Scheme,
    };
    use wasip2::io::streams::{InputStream, StreamError};

    use crate::ops::{self, HttpReply, OpStatus, Transport};

    /// Largest response body read into memory. A page of 250 events with descriptions is a
    /// few hundred KiB; anything past this is not a Calendar answer.
    const MAX_RESPONSE_BYTES: usize = 8 * 1024 * 1024;

    /// Connect, first-byte and between-bytes timeout for the one request.
    const HTTP_TIMEOUT: Duration = Duration::from_secs(30);

    struct Component;

    impl Guest for Component {
        fn run(input: ToolInput) -> ToolResult {
            // The only two environment reads in the crate. Everything below this module
            // takes both values, and the current time, as parameters, so the host tests
            // supply them directly.
            let config_json = std::env::var(crate::ARTIFACT_CONFIG_ENV).ok();
            let gateway_endpoint = std::env::var(crate::GATEWAY_ENDPOINT_ENV).ok();
            let now = murmur_time::now_rfc3339_millis();
            let response = ops::run(
                gateway_endpoint.as_deref(),
                config_json.as_deref(),
                input.data.as_deref().unwrap_or_default(),
                &now,
                &mut WasiHttp,
            );

            ToolResult {
                status: match response.status {
                    OpStatus::Passed => Status::Passed,
                    OpStatus::Failed => Status::Failed,
                    OpStatus::Error => Status::Error,
                },
                summary: Some(response.summary),
                data: Some(response.data),
                data_path: response.data_path,
                truncated: response.truncated,
                metadata: response.metadata,
                attachments: Vec::new(),
            }
        }
    }

    export!(Component);

    /// One blocking, bodiless GET over `wasi:http/outgoing-handler`.
    struct WasiHttp;

    impl Transport for WasiHttp {
        fn get(&mut self, url: &str, headers: &[(String, String)]) -> Result<HttpReply, String> {
            let response = dispatch_request(url, headers)?;
            let status = response.status();
            let retry_after = response
                .headers()
                .get("retry-after")
                .into_iter()
                .next()
                .map(|value| String::from_utf8_lossy(&value).into_owned());
            let body = consume_body(response)?;
            Ok(HttpReply {
                status,
                retry_after,
                body,
            })
        }
    }

    /// The text a `wasi:http` error code is reported with. The runtime refuses a keyed request
    /// whose credential no controller has supplied as `internal-error(some(message))`; that
    /// message names the credential and is passed on verbatim.
    fn error_text(code: ErrorCode) -> String {
        match code {
            ErrorCode::InternalError(Some(message)) => message,
            other => format!("{other:?}"),
        }
    }

    fn dispatch_request(
        url: &str,
        headers: &[(String, String)],
    ) -> Result<IncomingResponse, String> {
        let (scheme, authority, path_with_query) = split_url(url)?;

        let fields = Fields::new();
        for (name, value) in headers {
            fields
                .append(name, value.as_bytes())
                .map_err(|err| format!("failed to set header '{name}': {err:?}"))?;
        }
        let request = OutgoingRequest::new(fields);
        let set =
            |ok: Result<(), ()>, what: &str| ok.map_err(|()| format!("failed to set the {what}"));
        set(request.set_method(&Method::Get), "method")?;
        set(request.set_scheme(Some(&scheme)), "scheme")?;
        set(request.set_authority(Some(&authority)), "authority")?;
        set(request.set_path_with_query(Some(&path_with_query)), "path")?;

        // A host that refuses a timeout setter keeps its own default for it.
        let options = RequestOptions::new();
        let timeout = Some(HTTP_TIMEOUT.as_nanos() as u64);
        let _ = options.set_connect_timeout(timeout);
        let _ = options.set_first_byte_timeout(timeout);
        let _ = options.set_between_bytes_timeout(timeout);

        // A GET carries no body: take it, send the request, then finish it empty.
        let outgoing_body = request
            .body()
            .map_err(|()| "failed to acquire the request body".to_string())?;
        let future =
            wasip2::http::outgoing_handler::handle(request, Some(options)).map_err(error_text)?;
        OutgoingBody::finish(outgoing_body, None)
            .map_err(|err| format!("failed to finish the request body: {err:?}"))?;
        await_response(future)
    }

    fn await_response(future: FutureIncomingResponse) -> Result<IncomingResponse, String> {
        loop {
            match future.get() {
                Some(Ok(Ok(response))) => return Ok(response),
                Some(Ok(Err(code))) => return Err(error_text(code)),
                Some(Err(())) => return Err("response future already consumed".to_string()),
                None => future.subscribe().block(),
            }
        }
    }

    /// The response body, read until the stream closes or past [`MAX_RESPONSE_BYTES`].
    fn consume_body(response: IncomingResponse) -> Result<Vec<u8>, String> {
        let incoming_body = response
            .consume()
            .map_err(|()| "failed to consume the response body".to_string())?;
        let stream = incoming_body
            .stream()
            .map_err(|()| "failed to stream the response body".to_string())?;
        let mut bytes = Vec::new();
        loop {
            let chunk = read_chunk(&stream)?;
            if chunk.is_empty() {
                break;
            }
            bytes.extend_from_slice(&chunk);
            if bytes.len() > MAX_RESPONSE_BYTES {
                return Err(format!(
                    "response body exceeded {MAX_RESPONSE_BYTES} bytes; not reading further"
                ));
            }
        }
        drop(stream);
        let _ = IncomingBody::finish(incoming_body);
        Ok(bytes)
    }

    fn read_chunk(stream: &InputStream) -> Result<Vec<u8>, String> {
        match stream.blocking_read(16 * 1024) {
            Ok(chunk) => Ok(chunk),
            Err(StreamError::Closed) => Ok(Vec::new()),
            Err(err) => Err(format!("failed to read response stream: {err:?}")),
        }
    }

    /// The scheme, authority and path-with-query of an absolute `http(s)://` URL; an empty
    /// path is `/`.
    fn split_url(url: &str) -> Result<(Scheme, String, String), String> {
        let (scheme, rest) = if let Some(rest) = url.strip_prefix("https://") {
            (Scheme::Https, rest)
        } else if let Some(rest) = url.strip_prefix("http://") {
            (Scheme::Http, rest)
        } else {
            return Err(format!("URL must start with http:// or https://: '{url}'"));
        };
        let authority_end = rest.find(['/', '?']).unwrap_or(rest.len());
        let authority = rest[..authority_end].trim();
        if authority.is_empty() {
            return Err(format!("URL has no authority: '{url}'"));
        }
        let path_with_query = match &rest[authority_end..] {
            "" => "/".to_string(),
            query if query.starts_with('?') => format!("/{query}"),
            path => path.to_string(),
        };
        Ok((scheme, authority.to_string(), path_with_query))
    }
}

#[cfg(test)]
mod tests {
    //! Source-level invariants: the token-absence and read-only properties the rest of the
    //! suite cannot see from behaviour alone. Every needle is assembled with `concat!` so that
    //! this module is not its own evidence, and every file is cut at its own test module, if
    //! it has one.

    /// Every `src/*.rs` file, cut at `"\nmod tests {"` when present and lowercased.
    fn non_test_sources() -> Vec<(&'static str, String)> {
        [
            ("lib.rs", include_str!("lib.rs")),
            ("config.rs", include_str!("config.rs")),
            ("input.rs", include_str!("input.rs")),
            ("ops.rs", include_str!("ops.rs")),
            ("render.rs", include_str!("render.rs")),
            ("request.rs", include_str!("request.rs")),
        ]
        .into_iter()
        .map(|(name, source)| {
            let cut = source
                .find("\nmod tests {")
                .map_or(source, |at| &source[..at]);
            (name, cut.to_lowercase())
        })
        .collect()
    }

    #[test]
    fn every_source_file_is_covered() {
        // A new module the list above does not name would escape every needle below.
        let lib = include_str!("lib.rs");
        let declared = lib
            .lines()
            .filter(|line| line.starts_with("pub mod "))
            .count();
        assert_eq!(
            declared + 1,
            non_test_sources().len(),
            "non_test_sources must list lib.rs and every `pub mod` it declares"
        );
    }

    #[test]
    fn source_neither_reads_a_token_nor_builds_an_auth_header() {
        // The runtime attaches the header declared under `upstream_auth:`, so a tool-side
        // token read, header or refresh would put the credential back in the guest.
        for (name, source) in non_test_sources() {
            for needle in [
                concat!("\"author", "ization\""),
                concat!("bear", "er "),
                concat!("\"x-api", "-key\""),
                concat!("google_", "calendar_", "token"),
                concat!("api_", "key\""),
                concat!("refresh", "_token"),
                concat!("oauth2", ".googleapis"),
            ] {
                assert!(
                    !source.contains(needle),
                    "src/{name}: non-test source must not contain {needle}"
                );
            }
        }
    }

    #[test]
    fn source_reads_only_the_config_and_gateway_endpoint_variables() {
        let needle = concat!("env::", "var");
        let count: usize = non_test_sources()
            .iter()
            .map(|(_, source)| source.matches(needle).count())
            .sum();
        assert_eq!(count, 2, "exactly two environment reads, one per const");

        let lib = include_str!("lib.rs");
        for read in [
            concat!("env::", "var(crate::ARTIFACT_CONFIG_ENV)"),
            concat!("env::", "var(crate::GATEWAY_ENDPOINT_ENV)"),
        ] {
            assert!(lib.contains(read), "src/lib.rs must contain {read}");
        }
    }

    #[test]
    fn source_never_names_the_google_host() {
        // The operator's `gateway.endpoint` is the only place the destination is written.
        let needle = concat!("googleapis", ".com");
        for (name, source) in non_test_sources() {
            assert!(
                !source.contains(needle),
                "src/{name}: non-test source must not contain {needle}"
            );
        }
    }

    #[test]
    fn manifest_declares_the_auth_scheme_the_gateway_will_read() {
        // The runtime builds the auth header from these two fields, so a dropped quote pair
        // (`value: Bearer {key}` is not the same scalar) or a renamed key leaves the gateway
        // with no scheme to apply and the launch refused.
        const BLOCK: &str = "upstream_auth:\n  header: Authorization\n  value: \"Bearer {key}\"\n";
        assert!(
            include_str!("../murmur.yaml").contains(BLOCK),
            "tools/tool-google-calendar/murmur.yaml must contain verbatim:\n{BLOCK}"
        );
    }

    #[test]
    fn manifest_schema_root_declares_no_destinations() {
        let manifest = include_str!("../murmur.yaml");
        assert!(
            manifest.contains("input_schema:\n  type: object\n  murmur-destinations: []\n"),
            "input_schema's root must be `type: object` and declare `murmur-destinations: []`"
        );
        assert!(
            manifest.contains("\n  required: [op]\n"),
            "input_schema must require op"
        );
    }

    #[test]
    fn manifest_declares_no_capabilities_block() {
        // The tool's only egress is the gateway, which no network grant governs; the operator
        // narrows direct egress on the entry.
        let manifest = include_str!("../murmur.yaml");
        assert!(
            !manifest
                .lines()
                .any(|line| line.starts_with("capabilities:")),
            "murmur.yaml must not declare a capabilities: block"
        );
    }

    #[test]
    fn dispatch_request_sends_a_bodiless_get() {
        // The body is taken before `handle` and finished after it, empty: a body finished or
        // written first can block once the host stops reading.
        let source = include_str!("lib.rs");
        let start = source
            .find("fn dispatch_request(")
            .expect("lib.rs defines dispatch_request");
        let rest = &source[start..];
        let dispatch = &rest[..rest.find("\n    fn ").unwrap_or(rest.len())];
        let position = |needle: &str| {
            dispatch
                .find(needle)
                .unwrap_or_else(|| panic!("dispatch_request must contain {needle}"))
        };
        let body = position(".body()");
        let handle = position("outgoing_handler::handle(");
        let finish = position("OutgoingBody::finish(");
        let awaited = position("await_response(");
        assert!(body < handle, "the body is taken before handle");
        assert!(handle < finish, "handle must precede finishing the body");
        assert!(finish < awaited, "the response is awaited after the body");
        assert!(
            !dispatch.contains("write_body(") && !dispatch.contains("check_write"),
            "a GET writes no body"
        );
        assert!(
            dispatch.contains("Method::Get") && !dispatch.contains("Method::Post"),
            "the one method is GET"
        );
    }
}
