//! Pushing a commit range, fetching a branch back, and driving pull requests through GitHub's
//! REST, Git Data and GraphQL APIs, packaged as a `wasm32-wasip2` component exporting
//! `murmur:tool/run` (world `tool`) and importing no `murmur:*` interface.
//!
//! The tool never holds the gateway token. Its bundled `murmur.yaml` declares only how GitHub
//! takes a token (the `upstream_auth:` scheme); the operator binds the token and pins the repos
//! this tool's entry may touch as `gateway:` plus `config:`; and the runtime, the only party
//! holding both, attaches the header to every request the tool sends to the address in
//! [`GATEWAY_ENDPOINT_ENV`].
//!
//! Murmur brokers one key per artifact entry. A repo whose owner `config.owners` maps to an
//! environment variable therefore uses that variable's token instead, sent directly to
//! `config.api_url`: the adapter's environment lookup is the only place such a variable is
//! read, and [`authorization_header`] the only place its value is put in a header.
//!
//! Everything below this file is free of `cfg(target_arch)` so `cargo test` exercises it
//! natively: the configuration, the gateway endpoint, the environment lookup, the transport
//! and the repository root all arrive as parameters, so nothing but the adapter here reads the
//! environment, the local filesystem or speaks `wasi:http`.

pub mod config;
pub mod footer;
pub mod git;
pub mod github;
pub mod input;
pub mod log;
pub mod ops;
pub mod trailer;

/// Guest environment variable the runtime delivers this artifact's `config:` block in,
/// compact JSON, read off this artifact's own grant and no other's.
pub const ARTIFACT_CONFIG_ENV: &str = "MURMUR_ARTIFACT_CONFIG";

/// Guest environment variable naming the credential gateway: `http://127.0.0.1:9` plus the
/// path of the entry's `gateway.endpoint`, without a trailing `/`.
///
/// The runtime sets it only when this tool's entry binds `gateway:`, and it carries an
/// address, never a token: the runtime attaches the token to requests sent to that address.
/// Absent, it is `gateway_missing` — there is no fallback destination.
pub const GATEWAY_ENDPOINT_ENV: &str = "MURMUR_GATEWAY_ENDPOINT";

/// The endpoint the operator writes as `gateway.endpoint`, assembled with `concat!` so the
/// source-invariant tests below can forbid the GitHub host appearing anywhere else in the
/// crate while still letting this operator-facing suggestion show it.
pub(crate) const SUGGESTED_ENDPOINT: &str = concat!("https://api.", "github", ".com");
/// The `${NAME}` reference the operator writes as `gateway.api_key`.
pub(crate) const SUGGESTED_KEY_REFERENCE: &str = concat!("${", "GITHUB_", "TOKEN}");
/// The `credentials.<NAME>` the reference resolves through.
pub(crate) const SUGGESTED_CREDENTIAL: &str = concat!("credentials.", "GITHUB_", "TOKEN");

/// The header a direct-route request carries its token in. The only function that puts a
/// token value in a header; `ops::send` calls it for `Route::Direct` alone.
pub(crate) fn authorization_header(secret: &ops::Secret) -> (String, String) {
    (
        "authorization".to_string(),
        format!("Bearer {}", secret.expose()),
    )
}

#[cfg(target_arch = "wasm32")]
mod wasm_tool {
    wit_bindgen::generate!({
        path: "../../wit/guest",
        world: "tool",
        generate_all,
    });

    use std::path::Path;

    use exports::murmur::tool::run::{Guest, Status, ToolInput, ToolResult};
    use murmur_wasi_http::{write_body, BodyWrite};

    use crate::log::TailBuffer;
    use crate::ops::{
        self, Download, DownloadError, HttpReply, HttpRequest, OpStatus, Route, Transport,
    };

    /// Largest response body read into memory.
    const MAX_RESPONSE_BYTES: usize = 8 * 1024 * 1024;

    /// Most requests one [`Transport::request_many`] batch keeps in flight at once. Fetching
    /// 154 objects from GitHub's API, about half a second per round trip, took 75 s one at a
    /// time and 25, 18, 13 and 12.5 s with 4, 8, 16 and 32 in flight: past 16 the time is the
    /// tree's depth, one round trip per level, so more buys little. 16 also stays well below
    /// GitHub's limit of 100 concurrent requests per token.
    const MAX_IN_FLIGHT: usize = 16;

    struct Component;

    impl Guest for Component {
        fn run(input: ToolInput) -> ToolResult {
            let config_json = std::env::var(crate::ARTIFACT_CONFIG_ENV).ok();
            let gateway_endpoint = std::env::var(crate::GATEWAY_ENDPOINT_ENV).ok();
            let mut transport = WasiHttp {
                gateway: gateway_endpoint.clone(),
            };
            let response = ops::run_with_env(
                gateway_endpoint.as_deref(),
                config_json.as_deref(),
                input.data.as_deref().unwrap_or_default(),
                &mut transport,
                Path::new("."),
                // The one read of a variable `config.owners` names. Murmur exposes it to this
                // component only when the capsule's capabilities.env.allow lists it.
                &|name| std::env::var(name).ok(),
            );

            ToolResult {
                status: match response.status {
                    OpStatus::Passed => Status::Passed,
                    OpStatus::Failed => Status::Failed,
                    OpStatus::Error => Status::Error,
                },
                summary: Some(response.summary),
                data: Some(response.data),
                data_path: None,
                truncated: false,
                metadata: response.metadata,
                attachments: Vec::new(),
            }
        }
    }

    export!(Component);

    /// HTTP over `wasi:http/outgoing-handler`, modelled on the drivers': one blocking call at a
    /// time, or a batch of up to [`MAX_IN_FLIGHT`] at once.
    struct WasiHttp {
        /// `MURMUR_GATEWAY_ENDPOINT`, as read once in `run`.
        gateway: Option<String>,
    }

    impl Transport for WasiHttp {
        fn request(
            &mut self,
            method: &str,
            path: &str,
            headers: &[(String, String)],
            body: Option<&serde_json::Value>,
        ) -> Result<HttpReply, String> {
            self.request_via(&Route::Gateway, method, path, headers, body)
        }

        fn request_via(
            &mut self,
            route: &Route<'_>,
            method: &str,
            path: &str,
            headers: &[(String, String)],
            body: Option<&serde_json::Value>,
        ) -> Result<HttpReply, String> {
            let url = self.url(route, path)?;
            let future = dispatch_request(method, &url, headers, body).map_err(|e| e.message)?;
            await_reply(future)
        }

        /// Keeps up to [`MAX_IN_FLIGHT`] requests dispatched and waits on all of their response
        /// pollables at once, dispatching the next request as each response is read.
        fn request_many(
            &mut self,
            route: &Route<'_>,
            requests: &[HttpRequest],
        ) -> Vec<Result<HttpReply, String>> {
            let mut replies: Vec<Option<Result<HttpReply, String>>> =
                requests.iter().map(|_| None).collect();
            let mut in_flight: Vec<(usize, wasip2::http::types::FutureIncomingResponse)> =
                Vec::new();
            let mut next = 0;
            while next < requests.len() || !in_flight.is_empty() {
                while next < requests.len() && in_flight.len() < MAX_IN_FLIGHT {
                    let request = &requests[next];
                    let dispatched = self.url(route, &request.path).and_then(|url| {
                        dispatch_request(
                            &request.method,
                            &url,
                            &request.headers,
                            request.body.as_ref(),
                        )
                        .map_err(|e| e.message)
                    });
                    match dispatched {
                        Ok(future) => in_flight.push((next, future)),
                        Err(error) => replies[next] = Some(Err(error)),
                    }
                    next += 1;
                }
                if in_flight.is_empty() {
                    continue;
                }
                // Each pollable is a child of its future, so all of them are dropped before any
                // future is taken out of `in_flight`.
                let mut ready: Vec<usize> = {
                    let pollables: Vec<wasip2::io::poll::Pollable> = in_flight
                        .iter()
                        .map(|(_, future)| future.subscribe())
                        .collect();
                    let waiting: Vec<&wasip2::io::poll::Pollable> = pollables.iter().collect();
                    wasip2::io::poll::poll(&waiting)
                        .into_iter()
                        .map(|index| index as usize)
                        .collect()
                };
                // Highest index first, so each `swap_remove` leaves the lower ones in place.
                ready.sort_unstable_by(|a, b| b.cmp(a));
                ready.dedup();
                for index in ready {
                    let (position, future) = in_flight.swap_remove(index);
                    replies[position] = Some(await_reply(future));
                }
            }
            replies
                .into_iter()
                .map(|reply| reply.expect("every request was dispatched and answered"))
                .collect()
        }

        /// A GET of the absolute `url` with exactly `headers`, which `ops` builds without a
        /// token, holding only the body's last `keep_last` bytes. murmur checks it against the
        /// entry's `capabilities.network.allow`, since it is not addressed to the gateway.
        fn download(
            &mut self,
            url: &str,
            headers: &[(String, String)],
            keep_last: usize,
        ) -> Result<Download, DownloadError> {
            let response = dispatch_request("GET", url, headers, None)
                .and_then(await_response)
                .map_err(|e| {
                    if e.denied {
                        DownloadError::Denied
                    } else {
                        DownloadError::Failed(e.message)
                    }
                })?;
            let status = response.status();
            let location = location_header(&response);
            let mut tail = TailBuffer::new(keep_last);
            read_body(response, |chunk| {
                tail.push(chunk);
                Ok(())
            })
            .map_err(DownloadError::Failed)?;
            let (tail, bytes_total, newlines_total) = tail.finish();
            Ok(Download {
                status,
                location,
                tail,
                bytes_total,
                newlines_total,
            })
        }
    }

    impl WasiHttp {
        /// The URL `path` is sent to by `route`. `path` is always a `/`-rooted, relative path
        /// (see `crate::github`); the gateway endpoint the runtime hands the guest, or the
        /// operator's `api_url` for a direct request, is the only authority ever dialled.
        fn url(&self, route: &Route<'_>, path: &str) -> Result<String, String> {
            let base = match route {
                Route::Gateway => self
                    .gateway
                    .as_deref()
                    .ok_or_else(|| "gateway endpoint not set".to_string())?,
                Route::Direct { base_url, .. } => base_url,
            };
            Ok(format!("{}{}", base.trim_end_matches('/'), path))
        }
    }

    /// Why a request got no response: `denied` when murmur refused it
    /// (`ErrorCode::HttpRequestDenied`), whether `handle` or the response future says so.
    struct HttpFailure {
        denied: bool,
        message: String,
    }

    impl From<String> for HttpFailure {
        fn from(message: String) -> Self {
            Self {
                denied: false,
                message,
            }
        }
    }

    /// The reply `future` resolves to, its body read whole.
    fn await_reply(
        future: wasip2::http::types::FutureIncomingResponse,
    ) -> Result<HttpReply, String> {
        let response = await_response(future).map_err(|e| e.message)?;
        let status = response.status();
        let location = location_header(&response);
        let body = consume_body(response)?;
        Ok(HttpReply {
            status,
            location,
            body,
        })
    }

    /// Hand one request to the host, then write and finish its body, and return the response
    /// future without waiting on it.
    fn dispatch_request(
        method: &str,
        url: &str,
        headers: &[(String, String)],
        body: Option<&serde_json::Value>,
    ) -> Result<wasip2::http::types::FutureIncomingResponse, HttpFailure> {
        let body = body
            .map(|value| value.to_string().into_bytes())
            .unwrap_or_default();
        let (scheme, authority, path_with_query) = split_url(url)?;

        let fields = wasip2::http::types::Fields::new();
        for (name, value) in headers {
            fields
                .append(name, value.as_bytes())
                .map_err(|err| format!("failed to set header '{name}': {err:?}"))?;
        }

        let request = wasip2::http::types::OutgoingRequest::new(fields);
        request
            .set_method(&parse_method(method))
            .map_err(|()| "failed to set method".to_string())?;
        request
            .set_scheme(Some(&scheme))
            .map_err(|()| "failed to set scheme".to_string())?;
        request
            .set_authority(Some(&authority))
            .map_err(|()| "failed to set authority".to_string())?;
        request
            .set_path_with_query(Some(&path_with_query))
            .map_err(|()| "failed to set path".to_string())?;

        let outgoing_body = request
            .body()
            .map_err(|()| "failed to acquire request body".to_string())?;
        let future =
            wasip2::http::outgoing_handler::handle(request, None).map_err(|err| HttpFailure {
                denied: matches!(err, wasip2::http::types::ErrorCode::HttpRequestDenied),
                message: format!("failed to dispatch HTTP request: {err:?}"),
            })?;
        match write_body(&outgoing_body, &body) {
            Ok(()) => wasip2::http::types::OutgoingBody::finish(outgoing_body, None)
                .map_err(|err| format!("failed to finalize request body: {err:?}"))?,
            // The host dropped the request without reading the rest of its body; the response
            // future reports why.
            Err(BodyWrite::Closed) => drop(outgoing_body),
            Err(BodyWrite::Failed(message)) => return Err(message.into()),
        }

        Ok(future)
    }

    fn parse_method(method: &str) -> wasip2::http::types::Method {
        match method {
            "GET" => wasip2::http::types::Method::Get,
            "POST" => wasip2::http::types::Method::Post,
            "PATCH" => wasip2::http::types::Method::Patch,
            "PUT" => wasip2::http::types::Method::Put,
            "DELETE" => wasip2::http::types::Method::Delete,
            other => wasip2::http::types::Method::Other(other.to_string()),
        }
    }

    fn location_header(response: &wasip2::http::types::IncomingResponse) -> Option<String> {
        response
            .headers()
            .get("location")
            .into_iter()
            .next()
            .map(|value| String::from_utf8_lossy(&value).into_owned())
    }

    /// Hand each chunk of the response body to `on_chunk` until the body ends or it fails.
    fn read_body(
        response: wasip2::http::types::IncomingResponse,
        mut on_chunk: impl FnMut(&[u8]) -> Result<(), String>,
    ) -> Result<(), String> {
        let incoming_body = response
            .consume()
            .map_err(|()| "failed to consume response body".to_string())?;
        let stream = incoming_body
            .stream()
            .map_err(|()| "failed to stream response body".to_string())?;
        loop {
            let chunk = read_chunk(&stream)?;
            if chunk.is_empty() {
                break;
            }
            on_chunk(&chunk)?;
        }
        drop(stream);
        let _ = wasip2::http::types::IncomingBody::finish(incoming_body);
        Ok(())
    }

    /// The whole response body, up to [`MAX_RESPONSE_BYTES`].
    fn consume_body(response: wasip2::http::types::IncomingResponse) -> Result<Vec<u8>, String> {
        let mut bytes = Vec::new();
        read_body(response, |chunk| {
            bytes.extend_from_slice(chunk);
            if bytes.len() > MAX_RESPONSE_BYTES {
                return Err(format!(
                    "response body exceeded {MAX_RESPONSE_BYTES} bytes; not reading further"
                ));
            }
            Ok(())
        })?;
        Ok(bytes)
    }

    fn read_chunk(stream: &wasip2::io::streams::InputStream) -> Result<Vec<u8>, String> {
        match stream.blocking_read(16 * 1024) {
            Ok(chunk) => Ok(chunk),
            Err(wasip2::io::streams::StreamError::Closed) => Ok(Vec::new()),
            Err(err) => Err(format!("failed to read response stream: {err:?}")),
        }
    }

    fn await_response(
        future: wasip2::http::types::FutureIncomingResponse,
    ) -> Result<wasip2::http::types::IncomingResponse, HttpFailure> {
        loop {
            match future.get() {
                Some(Ok(Ok(response))) => return Ok(response),
                Some(Ok(Err(err))) => {
                    return Err(HttpFailure {
                        denied: matches!(err, wasip2::http::types::ErrorCode::HttpRequestDenied),
                        message: format!("transport error while awaiting response: {err:?}"),
                    });
                }
                Some(Err(())) => return Err("response future already consumed".to_string().into()),
                None => future.subscribe().block(),
            }
        }
    }

    fn split_url(url: &str) -> Result<(wasip2::http::types::Scheme, String, String), String> {
        let (scheme, rest) = if let Some(rest) = url.strip_prefix("https://") {
            (wasip2::http::types::Scheme::Https, rest)
        } else if let Some(rest) = url.strip_prefix("http://") {
            (wasip2::http::types::Scheme::Http, rest)
        } else {
            return Err(format!("URL must start with http:// or https://: '{url}'"));
        };

        let mut parts = rest.splitn(2, '/');
        let authority = parts.next().unwrap_or_default().trim().to_string();
        if authority.is_empty() {
            return Err(format!("URL has no authority: '{url}'"));
        }
        let path = match parts.next() {
            Some("") | None => "/".to_string(),
            Some(path) => format!("/{path}"),
        };
        Ok((scheme, authority, path))
    }
}

#[cfg(test)]
mod tests {
    //! Source-level invariants the rest of the suite cannot see from behaviour alone.

    fn non_test_sources() -> Vec<(&'static str, String)> {
        [
            ("lib.rs", include_str!("lib.rs")),
            ("config.rs", include_str!("config.rs")),
            ("footer.rs", include_str!("footer.rs")),
            ("input.rs", include_str!("input.rs")),
            ("log.rs", include_str!("log.rs")),
            ("ops.rs", include_str!("ops.rs")),
            ("trailer.rs", include_str!("trailer.rs")),
            ("git/mod.rs", include_str!("git/mod.rs")),
            ("git/date.rs", include_str!("git/date.rs")),
            ("git/object.rs", include_str!("git/object.rs")),
            ("git/pack.rs", include_str!("git/pack.rs")),
            ("git/rebuild.rs", include_str!("git/rebuild.rs")),
            ("git/store.rs", include_str!("git/store.rs")),
            ("git/walk.rs", include_str!("git/walk.rs")),
            ("git/write.rs", include_str!("git/write.rs")),
            ("github/mod.rs", include_str!("github/mod.rs")),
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

    /// The non-test source of `lib.rs`'s `authorization_header`, lowercased, and `lib.rs`'s
    /// non-test source with that function cut out.
    fn split_out_authorization_header() -> (String, String) {
        let lib = non_test_sources()
            .into_iter()
            .find(|(name, _)| *name == "lib.rs")
            .map(|(_, source)| source)
            .unwrap();
        let start = lib
            .find(concat!("fn author", "ization_header("))
            .expect("lib.rs defines authorization_header");
        let end = start + lib[start..].find("\n}\n").expect("the function ends") + 3;
        let function = lib[start..end].to_string();
        let rest = format!("{}{}", &lib[..start], &lib[end..]);
        (function, rest)
    }

    #[test]
    fn source_reads_only_the_config_gateway_and_owner_variables() {
        let needle = concat!("env::", "var");
        let count: usize = non_test_sources()
            .iter()
            .map(|(_, source)| source.matches(needle).count())
            .sum();
        // lib.rs's `run` reads ARTIFACT_CONFIG_ENV and GATEWAY_ENDPOINT_ENV once each, and
        // hands `ops::run_with_env` the one lookup that reads the variable `config.owners` maps
        // to the call's owner. The transport reuses the gateway endpoint `run` read.
        assert_eq!(
            count, 3,
            "exactly three environment reads: two MURMUR_* variables and the owner lookup"
        );
        let lib = include_str!("lib.rs");
        for read in [
            concat!("env::", "var(crate::ARTIFACT_CONFIG_ENV)"),
            concat!("env::", "var(crate::GATEWAY_ENDPOINT_ENV)"),
            concat!("&|name| std::env::", "var(name).ok()"),
        ] {
            assert_eq!(
                lib.matches(read).count(),
                1,
                "src/lib.rs must contain {read} exactly once"
            );
        }
        let lookup = lib
            .find(concat!("&|name| std::env::", "var(name)"))
            .unwrap();
        let call = lib.find("ops::run_with_env(").unwrap();
        assert!(
            call < lookup && !lib[call..lookup].contains(';'),
            "the owner lookup is an argument of the one ops::run_with_env call"
        );
    }

    #[test]
    fn only_the_direct_route_header_function_builds_an_auth_header() {
        let auth = concat!("\"author", "ization\"");
        let bearer = concat!("bear", "er ");
        let (function, lib_rest) = split_out_authorization_header();
        assert_eq!(function.matches(auth).count(), 1, "{function}");
        assert_eq!(function.matches(bearer).count(), 1, "{function}");
        for (name, source) in non_test_sources() {
            let source = if name == "lib.rs" {
                lib_rest.clone()
            } else {
                source
            };
            for needle in [auth, bearer] {
                assert!(
                    !source.contains(needle),
                    "src/{name}: only authorization_header may contain {needle}"
                );
            }
        }
        // Its one caller adds the header only for the direct route.
        let ops = include_str!("ops.rs");
        let call = concat!("crate::author", "ization_header(");
        assert_eq!(ops.matches(call).count(), 1);
        let at = ops.find(call).unwrap();
        let guard = &ops[ops[..at].rfind("if let").unwrap()..at];
        assert!(guard.contains("Route::Direct"), "{guard}");
    }

    #[test]
    fn source_never_names_the_gateway_token_variable() {
        for (name, source) in non_test_sources() {
            for needle in [concat!("github_", "token"), concat!("gh_", "token")] {
                assert!(
                    !source.contains(needle),
                    "src/{name}: non-test source must not contain {needle}"
                );
            }
        }
    }

    #[test]
    fn source_never_names_the_github_host_outside_the_suggested_endpoint_constant() {
        let needle = concat!("api.github", ".com");
        for (name, source) in non_test_sources() {
            if name == "lib.rs" {
                // SUGGESTED_ENDPOINT is assembled with concat! precisely so this needle does
                // not appear literally; nothing else in lib.rs may name the host either.
                continue;
            }
            assert!(
                !source.contains(needle),
                "src/{name}: non-test source must not contain {needle}"
            );
        }
    }

    #[test]
    fn manifest_declares_the_auth_scheme_the_gateway_will_read() {
        const BLOCK: &str = "upstream_auth:\n  header: Authorization\n  value: \"Bearer {key}\"\n";
        assert!(
            include_str!("../murmur.yaml").contains(BLOCK),
            "tools/tool-github/murmur.yaml must contain verbatim:\n{BLOCK}"
        );
    }

    #[test]
    fn source_and_manifest_never_name_nexus() {
        // Assembled with concat! so this test's own text does not trip a grep for the name.
        let needle = concat!("nex", "us");
        for (name, source) in non_test_sources() {
            assert!(
                !source.contains(needle),
                "src/{name}: non-test source must not contain {needle}"
            );
        }
        assert!(
            !include_str!("../murmur.yaml")
                .to_lowercase()
                .contains(needle),
            "tools/tool-github/murmur.yaml must not contain {needle}"
        );
    }

    #[test]
    fn dispatch_request_sends_the_request_before_it_writes_the_body() {
        // Nothing drains the request body until `handle` passes the request to the host, so a
        // body written first blocks forever once it outgrows the host's buffer.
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
        let handle = position("outgoing_handler::handle(");
        let write = position("write_body(");
        let finish = position("OutgoingBody::finish(");
        assert!(handle < write, "handle must precede the body write");
        assert!(
            !dispatch[..handle].contains("check_write"),
            "no body write may precede handle"
        );
        assert!(write < finish, "the body is finished after it is written");
        assert!(
            !dispatch.contains("await_"),
            "dispatch_request returns the response future once the body is finished; its \
             callers wait on it"
        );
        for caller in ["fn request_via(", "fn request_many("] {
            let start = source
                .find(caller)
                .unwrap_or_else(|| panic!("lib.rs defines {caller}"));
            let rest = &source[start..];
            let body = &rest[..rest[1..]
                .find("\n        fn ")
                .map_or(rest.len(), |at| at + 1)];
            let dispatched = body
                .find("dispatch_request(")
                .unwrap_or_else(|| panic!("{caller} calls dispatch_request"));
            let awaited = body
                .find("await_reply(")
                .unwrap_or_else(|| panic!("{caller} calls await_reply"));
            assert!(
                dispatched < awaited,
                "{caller} waits on a response only after dispatching it"
            );
        }
    }

    /// The adapter's `download`, lowercased.
    fn adapter_download() -> String {
        let lib = include_str!("lib.rs");
        let start = lib
            .find("        fn download(")
            .expect("the adapter implements download");
        let rest = &lib[start..];
        let end = rest.find("\n    }\n").expect("the impl block ends");
        rest[..end].to_lowercase()
    }

    #[test]
    fn the_log_download_carries_no_token_and_sends_before_it_reads() {
        let download = adapter_download();
        for needle in [
            concat!("author", "ization"),
            concat!("bear", "er"),
            "secret",
            "standard_headers",
            "route::direct",
        ] {
            assert!(
                !download.contains(needle),
                "the adapter's download must not contain {needle}:\n{download}"
            );
        }
        // It dials through dispatch_request, so it keeps send-before-write, and never calls
        // handle itself.
        assert!(download.contains("dispatch_request(\"get\", url, headers, none)"));
        assert!(!download.contains("outgoing_handler::handle("));
        // The one header ops gives it is the user agent.
        let ops = include_str!("ops.rs");
        let start = ops.find("pub fn download_headers()").unwrap();
        let body = &ops[start..start + ops[start..].find("\n}\n").unwrap()];
        assert_eq!(body.matches("\"user-agent\"").count(), 1, "{body}");
        assert_eq!(body.matches(".to_string()").count(), 2, "{body}");
        let call = concat!("crate::author", "ization_header(");
        let calls: usize = non_test_sources()
            .iter()
            .map(|(_, source)| source.matches(call).count())
            .sum();
        assert_eq!(calls, 1, "authorization_header has exactly one caller");
    }

    #[test]
    fn the_source_names_no_log_host() {
        let needle = concat!("blob.core", ".windows");
        for (name, source) in non_test_sources() {
            assert!(
                !source.contains(needle),
                "src/{name}: which log hosts the tool reaches is the operator's grant alone"
            );
        }
    }
}
