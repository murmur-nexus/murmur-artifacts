# tool-google-calendar

Read-only Google Calendar access for Murmur capsules: the calendars a token sees, the single
events of one calendar in a time range ordered by start time, and one event. The OAuth access
token is kept fresh by Murmur's own sign in, or supplied by a controller while the capsule runs,
and attached by the runtime either way, so the tool never holds, reads or refreshes it.

**Credential:** required — an OAuth 2.0 access token in `GOOGLE_CALENDAR_TOKEN` for `https://www.googleapis.com` with the `calendar.readonly` scope, which the credential gateway attaches (declared in `auth:` in `murmur.yaml`). It arrives one of two ways, and either is enough: Murmur signs in once with `mur auth login` and the gateway keeps the token fresh, or a controller supplies it with `mur control secret`. The runtime never reads the declaration; `mur` v0.15.0 and earlier pack it without checking it, and a later `mur` checks it at build.

```bash
mur install -g murmur/tool-google-calendar@0.2.0
```

The agent sends one of three ops:

| Op | Input | Reads |
|---|---|---|
| `list_calendars` | `{"op": "list_calendars", "max_results"?: n}` | The calendars the token sees |
| `list_events` | `{"op": "list_events", "calendar_id"?, "time_min"?, "time_max"?, "query"?, "max_results"?}` | One calendar's single events in a range, by start time |
| `get_event` | `{"op": "get_event", "calendar_id"?, "event_id"}` | One event |

The agent gets back plain text, at most the operator's `max_output_bytes`. Descriptions and
attendees are off unless the operator turns them on. The runtime fences the text as untrusted
content; the tool passes it through unaltered.

WASM component (`wasm32-wasip2`), exporting `murmur:tool/run`. It needs murmur v0.12.0 or later
for WIT level 8, the per-entry credential gateway and the control surface's `control.secrets`. The
component, unchanged since 0.1.0, was run against murmur `main` after v0.15.0 (`0.16.0-dev`), not
against a release.

Murmur's sign in needs a `mur` built from murmur commit `6532f433` or later. No release up to
v0.15.0 has it. [Signing in with Murmur](#signing-in-with-murmur) was run with that commit against
a local stand-in for Google's token endpoint and API, not against Google. Building this manifest
needs such a `mur` too: v0.15.0 and earlier pack it unchecked, and a later commit from before
`6532f433` that checks `auth:` refuses it with `E-BLD-010`.

## Signing in with Murmur

Murmur signs you in to Google once and its credential gateway keeps the access token fresh from
then on. No controller is involved. Run, once:

```bash
mur auth login GOOGLE_CALENDAR_TOKEN --artifact murmur/tool-google-calendar --client-id <client id>
```

### Getting a client id

The client id is that of your own Google OAuth client, of type Desktop app:

1. In the [Google Cloud console](https://console.cloud.google.com/), pick or create a project.
2. Enable the **Google Calendar API** for it, from **APIs & Services → Library**.
3. Configure the OAuth consent screen. While its publishing status is Testing, add your own Google
   account as a test user.
4. Under **APIs & Services → Credentials**, choose **Create credentials → OAuth client ID**, pick
   the application type **Desktop app**, and create it.
5. Copy its client ID. That is `<client id>` in the command above.

Creating the client also gives it a client secret. Google's token endpoint asks a Desktop app
client for it, so the first sign in does not finish without
[the client secret](#the-client-secret) step below.

### What the command writes

`--artifact` reads the sign-in method from the installed artifact's own `murmur.yaml`. When
`~/.murmur/config.yaml` holds no `oauth.GOOGLE_CALENDAR_TOKEN` entry, the command creates one from
that declaration and your client id, says what it wrote, and then signs you in:

```yaml
oauth:
  GOOGLE_CALENDAR_TOKEN:
    authorize_url: https://accounts.google.com/o/oauth2/v2/auth
    token_url: https://oauth2.googleapis.com/token
    authorize_params: { access_type: offline, prompt: consent }
    client_id: <client id>
    scopes: [https://www.googleapis.com/auth/calendar.readonly]
```

An existing `oauth.GOOGLE_CALENDAR_TOKEN` entry is never overwritten; edit it by hand to change it.
`access_type: offline` and `prompt: consent` make Google return the refresh token the gateway
refreshes from.

### The client secret

`mur auth login` takes no client secret on its command line, and the entry it writes holds none.
The entry names it as a reference, `client_secret: ${NAME}`, and the value lives under
`credentials:` in the same file, so every value under `oauth:` can be shown without exposing it.
After the first command has written the entry, store the secret, point the entry at it, and sign
in again. Keep the single quotes, so the shell passes the reference as written:

```bash
mur config set -g credentials.GOOGLE_CLIENT_SECRET <client secret>
mur config set -g oauth.GOOGLE_CALENDAR_TOKEN.client_secret '${GOOGLE_CLIENT_SECRET}'
mur auth login GOOGLE_CALENDAR_TOKEN
```

To sign in only once, write the whole entry, `client_secret` included, before the first
`mur auth login`; `--artifact` then keeps your entry as it is.

### The capsule entry

Bind the token's name on the tool's own entry as `gateway.api_key`, and list nothing under
`control.secrets`:

```yaml
name: calendar-agent
version: 0.1.0

artifacts:
  - name: murmur/driver-anthropic
    version: "0.26.0"
    runtime: driver
    gateway:
      endpoint: https://api.anthropic.com
      api_key: ${ANTHROPIC_API_KEY}
  - name: murmur/tool-google-calendar
    version: 0.2.0
    runtime: tool
    gateway:
      endpoint: https://www.googleapis.com
      api_key: ${GOOGLE_CALENDAR_TOKEN}
    capabilities:
      network:
        allow: []
    config:
      config_version: 1
      max_results: { default: 10, max: 25 }
      calendar_ids: [primary]
      include_descriptions: false
      include_attendees: false

inference:
  transport: http
  model: claude-sonnet-5-5
  driver:
    artifact: murmur/driver-anthropic
```

With an `oauth.GOOGLE_CALENDAR_TOKEN` entry and the name absent from `control.secrets`, the gateway
uses the signed-in token for `${GOOGLE_CALENDAR_TOKEN}`. It refreshes the access token before it
expires and once after a `401`. A name listed in `control.secrets` is never read from the config,
so listing it here would switch the entry to the controller path below.

The tool's error messages describe the controller path. When one says a controller must supply a
fresh token with `mur control secret`, check the sign in instead, and sign in again if it has
lapsed:

```bash
mur auth status GOOGLE_CALENDAR_TOKEN
mur auth login GOOGLE_CALENDAR_TOKEN
```

## Alternative: a controller supplies the token

A controller such as Nexus can sign the user in and supply the token instead. Bind the token's
name on the tool's own entry as `gateway.api_key`, and list the same name under the capsule's
top-level `control.secrets`. The capsules here and above use `murmur/driver-anthropic` 0.26.0, which
needs murmur 0.16.0 or later, the first release after v0.15.0:

```yaml
name: calendar-agent
version: 0.1.0

artifacts:
  - name: murmur/driver-anthropic
    version: "0.26.0"
    runtime: driver
    gateway:
      endpoint: https://api.anthropic.com
      api_key: ${ANTHROPIC_API_KEY}
  - name: murmur/tool-google-calendar
    version: 0.2.0
    runtime: tool
    gateway:
      endpoint: https://www.googleapis.com
      api_key: ${GOOGLE_CALENDAR_TOKEN}
    capabilities:
      network:
        allow: []
    config:
      config_version: 1
      max_results: { default: 10, max: 25 }
      calendar_ids: [primary]
      include_descriptions: false
      include_attendees: false

inference:
  transport: http
  model: claude-sonnet-5-5
  driver:
    artifact: murmur/driver-anthropic

control:
  secrets: [GOOGLE_CALENDAR_TOKEN]
```

`control:` is a top-level key of the capsule, not part of the tool's entry, and it needs an
`inference:` block, so the capsule is an agent capsule.

The capsule launches without a value. Once it runs, the controller supplies the token on
standard input:

```bash
printf '%s\n' "$TOKEN" | mur control secret GOOGLE_CALENDAR_TOKEN
```

```text
secret: GOOGLE_CALENDAR_TOKEN
set:    yes (new)
```

A user cannot paste the token into the config: a Google access token expires in about an hour,
and a name listed in `control.secrets` is never read from the config's `credentials:` or from the
environment. The controller — Nexus, or any program that signs the user in with the
`https://www.googleapis.com/auth/calendar.readonly` scope and refreshes the token — runs the same
command with a fresh token before the old one expires.

## Who holds the token

The tool never holds, reads, refreshes or builds the token. Its bundled `murmur.yaml` declares how
Google takes one:

```yaml
upstream_auth:
  header: Authorization
  value: "Bearer {key}"
```

and declares, for people and registries, which credential it needs and who supplies it:

```yaml
auth:
  requirement: required
  methods:
    - kind: oauth2
      credential: GOOGLE_CALENDAR_TOKEN
      endpoint: https://www.googleapis.com
      scopes: [https://www.googleapis.com/auth/calendar.readonly]
      expires: true
      supplied_by: gateway
      authorize_url: https://accounts.google.com/o/oauth2/v2/auth
      token_url: https://oauth2.googleapis.com/token
      authorize_params: { access_type: offline, prompt: consent }
      note: Murmur signs in with mur auth login and the operator's own Google client id, and keeps the token fresh.
    - kind: oauth2
      credential: GOOGLE_CALENDAR_TOKEN
      endpoint: https://www.googleapis.com
      scopes: [https://www.googleapis.com/auth/calendar.readonly]
      expires: true
      supplied_by: controller
      note: A controller such as Nexus signs in, refreshes and supplies the token.
```

The first method is Murmur's sign in, which `mur auth login --artifact` reads; the second is the
controller path. Neither holds a client id or secret: those are the operator's, in their own
`~/.murmur/config.yaml`.

The runtime gives the tool one address, `MURMUR_GATEWAY_ENDPOINT`, and that variable carries no
token. The tool sends a plain-HTTP GET to that address. On every request the runtime reads the
token, the one the gateway refreshed from the sign in or the one the controller supplied, attaches exactly one `Authorization` header rendered from it, and
forwards the request over TLS to `gateway.endpoint`. If Google answers `401`, the runtime refreshes
a signed-in token and resends once; with a controller, it re-reads the secret and resends once
when its value has changed. The token never reaches the trace, disk,
stderr or the tool's environment.

## Limits

1. With a controller, a control secret cannot be passed on to a sub capsule, so the capsule that holds this tool must
   be the one the controller supplies the token to.
2. The tool never refreshes the token. With a controller, when it expires every call returns
   `upstream_unauthorized` until the controller supplies a new one. Before the first supply, every call returns
   `transport_error` with the runtime's message naming the credential that has not been injected,
   and nothing is sent.
3. `list_calendars` reads one page of 250 calendars. Calendars past it are not shown, whether or
   not `calendar_ids` lists them.
4. Google issues refresh tokens that expire after 7 days to a client whose consent screen is left
   in Testing. With Murmur's sign in, run `mur auth login GOOGLE_CALENDAR_TOKEN` again when that
   happens, or publish the consent screen.

## Network

The tool's only egress is the credential gateway. The entry's `network.allow: []` gives it no
direct egress, and it needs none.

## Untrusted content

Event titles, descriptions, locations and attendee names are written by other people, including
anyone who can send the user an invitation. The runtime fences the tool's output as untrusted
content, and the tool passes every string through byte for byte: nothing is escaped, stripped or
sanitised. Descriptions and attendees, the fields most likely to carry long or hostile text, are
off unless the operator turns them on.

## Configuration

The optional `config:` block on the entry. Without one, the defaults apply and the output says
`[defaults in use — no config: block on this entry]`.

| Key | Type | Default | Bounds |
|---|---|---|---|
| `config_version` | integer | — | Required when the block exists; must be `1` |
| `max_results` | mapping `{default, max}` | `{default: 10, max: 25}` | Each `1..=250`, `default <= max`, no other sub-key |
| `max_output_bytes` | integer | `16384` | `2048..=65536` |
| `calendar_ids` | list of strings | `[]`, any calendar the token sees | At most 100, each trimmed, non-empty, no control character |
| `include_descriptions` | bool | `false` | A non-bool is refused |
| `include_attendees` | bool | `false` | A non-bool is refused |

A credential-shaped top-level key (containing `key`, `token`, `secret`, `password`, `authoriz`,
`bearer` or `credential`) is refused: the token belongs on the entry's `gateway:`, never in
`config:`. Other unknown top-level keys are tolerated as annotations. Every refusal is
`config_invalid` and names its key.

`calendar_ids` is an allowlist matched exactly. `list_events` and `get_event` on a calendar it does
not list return `calendar_not_allowed` before anything is sent; `primary`, the default
`calendar_id`, must be listed to be read. `list_calendars` shows only listed calendars, and the
user's primary calendar when `primary` is listed.

## Input

| Field | Ops | Required | Rule |
|---|---|---|---|
| `op` | all | yes | `list_calendars`, `list_events` or `get_event` |
| `calendar_id` | `list_events`, `get_event` | no | Trimmed, non-empty, at most 512 characters, no control character, not `.` or `..`; default `primary` |
| `event_id` | `get_event` | yes | Trimmed, non-empty, at most 1024 characters, no control character, not `.` or `..` |
| `time_min` | `list_events` | no | RFC 3339 date-time with an offset; default now |
| `time_max` | `list_events` | no | RFC 3339 date-time with an offset, after `time_min`; default no end |
| `query` | `list_events` | no | Trimmed, non-empty, at most 400 characters |
| `max_results` | `list_calendars`, `list_events` | no | Integer of at least 1; clamped to the operator's `max_results.max` |

A date-time is `YYYY-MM-DDTHH:MM:SS`, an optional fraction of 1 to 9 digits, then `Z` or `±HH:MM`,
such as `2026-12-12T09:00:00Z` or `2026-12-12T09:00:00+01:00`. A date alone is refused with the
suggestion `<date>T00:00:00Z`. Times are sent to Google as written. A field the op does not take
is refused, and naming an operator key (`max_output_bytes`, `calendar_ids`,
`include_descriptions`, `include_attendees`, `config_version`) is refused with a message saying
the operator sets it in `config:`. The input may also arrive as the same object JSON-encoded as a
string.

Each call sends exactly one GET:

| Op | Request |
|---|---|
| `list_calendars` | `/calendar/v3/users/me/calendarList?maxResults=250` |
| `list_events` | `/calendar/v3/calendars/{calendar_id}/events?singleEvents=true&orderBy=startTime&maxResults={n}&timeMin={t}[&timeMax={t}][&q={query}]` |
| `get_event` | `/calendar/v3/calendars/{calendar_id}/events/{event_id}` |

Every path segment and query value is percent-encoded.

## Output

`list_events`:

```text
Google Calendar: 2 events in primary, 2026-12-12T12:00:00.000Z (now) to 2026-12-19T00:00:00Z (requested 10, capped at 25)
descriptions: off, attendees: off

[1] Team sync
when: 2026-12-14T09:00:00+01:00 → 2026-12-14T09:30:00+01:00
where: Room 4
id: abc123

[2] Holiday
when: 2026-12-25 → 2026-12-26 (all day)
id: def456
```

The header names the calendar, the range (`(now)` when `time_min` defaulted, `open end` without
`time_max`), the query when given, and the requested and capped counts. When Google has more
events in the range than were returned, `[more events in this range than shown; narrow time_min
and time_max to see the rest]` follows. An event block adds `status:` when the status is not
`confirmed`; with `include_attendees` it adds `organizer:` and an `attendees:` list of
`  - <name> <email> (<response>)[, organizer][, optional]`; with `include_descriptions` it adds
`description:` and the description, verbatim, on the next line.

`list_calendars` starts with `Google Calendar: <total> calendars, showing <k> (requested <r>,
capped at <c>)`, then `[filtered by the operator's calendar_ids]` when the allowlist is set; each
block holds the calendar's title, `id:`, `access:`, `time zone:`, `primary` for the primary
calendar, and its description only with `include_descriptions`. `get_event` starts with `Google
Calendar event <event_id> in <calendar_id>` and the flags line, then the event as block `[1]`.

When the text would pass `max_output_bytes`, whole blocks are kept in order while they fit, at
least one block is shown (cut with `…` when it alone is too long), and the text ends with
`[truncated: <k> of <total> events shown within <budget> bytes]`. Nothing is written to disk: the
full response would hold the descriptions and attendees the operator left off.

## Errors

A failure returns `{"ok": false, "error_kind": …, "message": …}`, plus `http_status` and Google's
`reason` for an upstream failure and `retry_after` for a `429`.

| `error_kind` | Status | When |
|---|---|---|
| `invalid_input` | failed | The input is refused, or `time_max` is not after `time_min` |
| `calendar_not_allowed` | failed | The calendar is not in the operator's `calendar_ids` |
| `not_found` | failed | Google answered `404` or `410` |
| `config_invalid` | error | The `config:` block is refused |
| `gateway_missing` | error | The entry binds no `gateway:` |
| `upstream_unauthorized` | error | Google answered `401` — the token has probably expired, so sign in again or have the controller supply a fresh one — or `403` because the token lacks the `calendar.readonly` scope |
| `rate_limited` | error | Google answered `429`, or `403` with `rateLimitExceeded`, `userRateLimitExceeded`, `quotaExceeded` or `dailyLimitExceeded` |
| `upstream_rejected` | error | Google answered `400`, or any other `403` |
| `upstream_error` | error | Google answered any other non-2xx status |
| `transport_error` | error | The request failed, including the runtime's refusal of a call with no token: the controller has not supplied one, or nobody has signed in (`E-RUN-069`) |
| `response_invalid` | error | A 2xx body that is not a JSON object, an `items` that is not a list, or an event without an `id` |

Every check runs before the request, so a refused call sends nothing. Each call sends at most one
request and never retries.

## Development

```bash
cargo test -p tool-google-calendar
cargo build -p tool-google-calendar --target wasm32-wasip2 --release
./scripts/validate-component.sh target/wasm32-wasip2/release/tool_google_calendar.wasm
MUR_BIN=/path/to/mur cargo test -p tool-google-calendar --test mur_run_gateway -- --ignored
```

The host tests run against a recording fake transport, and `tests/wasm_component.rs` runs the
built component against a loopback fake Google; no test reaches Google. `mur_run_gateway` launches
a real `mur` and pipes a random marker into `mur control secret` mid-session; it needs a `mur`
with the control surface's secrets.
