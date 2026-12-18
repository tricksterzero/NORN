//! WinHTTP による HTTP の GET。プロキシは Windows の設定に従う。

use windows::Win32::Networking::WinHttp::{
    WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY, WINHTTP_FLAG_SECURE, WINHTTP_OPEN_REQUEST_FLAGS, WINHTTP_QUERY_FLAG_NUMBER,
    WINHTTP_QUERY_RETRY_AFTER, WINHTTP_QUERY_STATUS_CODE, WinHttpCloseHandle, WinHttpConnect, WinHttpOpen,
    WinHttpOpenRequest, WinHttpQueryDataAvailable, WinHttpQueryHeaders, WinHttpReadData, WinHttpReceiveResponse,
    WinHttpSendRequest, WinHttpSetTimeouts,
};
use windows::core::PCWSTR;

/// 名前解決・接続・送信・受信のそれぞれの時間切れ（ミリ秒）。
const TIMEOUT_MS: i32 = 30_000;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Response {
    pub status: u16,
    /// `Retry-After` の値（ヘッダーが無ければ `None`）。
    pub retry_after: Option<String>,
    pub body: Vec<u8>,
}

/// 接続できない・時間切れ・URL が読めないなど、HTTP の応答を受け取れなかったこと。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HttpError(pub String);

/// 送る先の URL を分けたもの。
#[derive(Debug, Clone, PartialEq, Eq)]
struct Target {
    secure: bool,
    host: String,
    port: u16,
    path: String,
}

/// `http://` か `https://` の URL を分ける。ユーザー名・パスワード付きの URL は受け付けない。
fn split_url(url: &str) -> Result<Target, HttpError> {
    let (secure, rest) = if let Some(rest) = url.strip_prefix("https://") {
        (true, rest)
    } else if let Some(rest) = url.strip_prefix("http://") {
        (false, rest)
    } else {
        return Err(HttpError(format!("unsupported URL scheme: {url}")));
    };
    let (authority, path) = match rest.find('/') {
        Some(slash) => (&rest[..slash], &rest[slash..]),
        None => (rest, "/"),
    };
    if authority.is_empty() || authority.contains('@') {
        return Err(HttpError(format!("unsupported URL authority: {url}")));
    }
    let default_port = if secure { 443 } else { 80 };
    let (host, port) = match authority.rsplit_once(':') {
        Some((host, port)) if !host.is_empty() => {
            (host, port.parse::<u16>().map_err(|_| HttpError(format!("invalid port: {url}")))?)
        }
        Some(_) => return Err(HttpError(format!("unsupported URL authority: {url}"))),
        None => (authority, default_port),
    };
    Ok(Target { secure, host: host.to_string(), port, path: path.to_string() })
}

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(std::iter::once(0)).collect()
}

/// WinHTTP のハンドル。破棄で閉じる。
struct Handle(*mut core::ffi::c_void);

impl Handle {
    fn new(raw: *mut core::ffi::c_void, what: &str) -> Result<Self, HttpError> {
        if raw.is_null() {
            Err(HttpError(format!("{what} failed: {}", windows::core::Error::from_thread())))
        } else {
            Ok(Self(raw))
        }
    }
}

impl Drop for Handle {
    fn drop(&mut self) {
        // SAFETY: WinHTTP が返した有効なハンドルで、ここで一度だけ閉じる。
        unsafe {
            let _ = WinHttpCloseHandle(self.0);
        }
    }
}

/// `url` へ GET を送る。`headers` は `(名前, 値)`。
/// 応答のステータスが何であっても `Ok` で返す（エラーとして扱うかは呼び出し側が決める）。
pub fn get(url: &str, user_agent: &str, headers: &[(&str, &str)]) -> Result<Response, HttpError> {
    let target = split_url(url)?;
    for (name, value) in headers {
        if name.contains([':', '\r', '\n']) || value.contains(['\r', '\n']) {
            return Err(HttpError(format!("invalid header: {name}")));
        }
    }
    let header_block: String = headers.iter().map(|(name, value)| format!("{name}: {value}\r\n")).collect();
    let header_wide: Vec<u16> = header_block.encode_utf16().collect();

    let agent = wide(user_agent);
    let host = wide(&target.host);
    let path = wide(&target.path);
    let verb = wide("GET");

    // SAFETY: 渡す文字列はこの関数の終わりまで生きている、終端の 0 付きの UTF-16。
    // ハンドルは `Handle` が閉じる（子のハンドルを先に閉じるよう、宣言の逆順で破棄される）。
    unsafe {
        let session = Handle::new(
            WinHttpOpen(PCWSTR(agent.as_ptr()), WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY, PCWSTR::null(), PCWSTR::null(), 0),
            "WinHttpOpen",
        )?;
        WinHttpSetTimeouts(session.0, TIMEOUT_MS, TIMEOUT_MS, TIMEOUT_MS, TIMEOUT_MS)
            .map_err(|e| HttpError(format!("WinHttpSetTimeouts failed: {e}")))?;
        let connect = Handle::new(WinHttpConnect(session.0, PCWSTR(host.as_ptr()), target.port, 0), "WinHttpConnect")?;
        let flags = if target.secure { WINHTTP_FLAG_SECURE } else { WINHTTP_OPEN_REQUEST_FLAGS(0) };
        let request = Handle::new(
            WinHttpOpenRequest(
                connect.0,
                PCWSTR(verb.as_ptr()),
                PCWSTR(path.as_ptr()),
                PCWSTR::null(),
                PCWSTR::null(),
                std::ptr::null(),
                flags,
            ),
            "WinHttpOpenRequest",
        )?;
        let header_arg = if header_wide.is_empty() { None } else { Some(header_wide.as_slice()) };
        WinHttpSendRequest(request.0, header_arg, None, 0, 0, 0)
            .map_err(|e| HttpError(format!("WinHttpSendRequest failed: {e}")))?;
        WinHttpReceiveResponse(request.0, std::ptr::null_mut())
            .map_err(|e| HttpError(format!("WinHttpReceiveResponse failed: {e}")))?;

        let mut status: u32 = 0;
        let mut status_len = size_of::<u32>() as u32;
        WinHttpQueryHeaders(
            request.0,
            WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER,
            PCWSTR::null(),
            Some((&raw mut status).cast()),
            &mut status_len,
            std::ptr::null_mut(),
        )
        .map_err(|e| HttpError(format!("status code unavailable: {e}")))?;
        let status = u16::try_from(status).map_err(|_| HttpError(format!("invalid status code: {status}")))?;

        let retry_after = query_text_header(request.0, WINHTTP_QUERY_RETRY_AFTER);

        let mut body = Vec::new();
        loop {
            let mut available: u32 = 0;
            WinHttpQueryDataAvailable(request.0, &mut available)
                .map_err(|e| HttpError(format!("reading the response failed: {e}")))?;
            if available == 0 {
                break;
            }
            let start = body.len();
            body.resize(start + available as usize, 0);
            let mut read: u32 = 0;
            WinHttpReadData(request.0, body[start..].as_mut_ptr().cast(), available, &mut read)
                .map_err(|e| HttpError(format!("reading the response failed: {e}")))?;
            body.truncate(start + read as usize);
            if read == 0 {
                break;
            }
        }
        Ok(Response { status, retry_after, body })
    }
}

/// 文字列のヘッダーを読む。無い・読めなければ `None`。
///
/// # Safety
/// `request` は応答を受け取った後の有効な WinHTTP の要求のハンドル。
unsafe fn query_text_header(request: *mut core::ffi::c_void, info_level: u32) -> Option<String> {
    let mut buffer = [0u16; 256];
    let mut len = size_of_val(&buffer) as u32;
    // SAFETY: バッファとその大きさ（バイト数）を正しく渡している。
    unsafe {
        WinHttpQueryHeaders(
            request,
            info_level,
            PCWSTR::null(),
            Some(buffer.as_mut_ptr().cast()),
            &mut len,
            std::ptr::null_mut(),
        )
        .ok()?;
    }
    let chars = (len as usize / 2).min(buffer.len());
    Some(String::from_utf16_lossy(&buffer[..chars]))
}

#[cfg(test)]
pub mod test_server {
    //! テスト用の偽の HTTP サーバー。決まった数の接続を順に受け、届いた要求の頭（ヘッダーまで）を返す。

    use std::io::{BufRead, BufReader, Write};
    use std::net::TcpListener;
    use std::thread;

    pub struct FakeServer {
        pub url: String,
        handle: Option<thread::JoinHandle<Vec<String>>>,
    }

    impl FakeServer {
        /// `response` をそのまま1回返すサーバーを `127.0.0.1` の空いているポートで始める。
        pub fn start(path: &str, response: &'static str) -> Self {
            Self::start_sequence(path, vec![response])
        }

        /// 接続ごとに `responses` を順に返すサーバーを始める。
        pub fn start_sequence(path: &str, responses: Vec<&'static str>) -> Self {
            let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
            let url = format!("http://127.0.0.1:{}{path}", listener.local_addr().unwrap().port());
            let handle = thread::spawn(move || {
                let mut heads = Vec::new();
                for response in responses {
                    let (stream, _) = listener.accept().expect("accept");
                    let mut reader = BufReader::new(stream.try_clone().unwrap());
                    let mut head = String::new();
                    loop {
                        let mut line = String::new();
                        if reader.read_line(&mut line).unwrap_or(0) == 0 || line == "\r\n" {
                            break;
                        }
                        head.push_str(&line);
                    }
                    let mut stream = stream;
                    stream.write_all(response.as_bytes()).unwrap();
                    stream.flush().unwrap();
                    heads.push(head);
                }
                heads
            });
            Self { url, handle: Some(handle) }
        }

        /// 届いた要求の頭（1つ目）。サーバーのスレッドの終わりを待つ。
        pub fn request_head(self) -> String {
            self.request_heads().remove(0)
        }

        /// 届いた要求の頭の全部。決めた数の接続を受け終わるまで待つ。
        pub fn request_heads(mut self) -> Vec<String> {
            self.handle.take().unwrap().join().unwrap()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::test_server::FakeServer;
    use super::*;

    #[test]
    fn split_url_cases() {
        assert_eq!(
            split_url("https://api.anthropic.com/api/oauth/usage").unwrap(),
            Target { secure: true, host: "api.anthropic.com".into(), port: 443, path: "/api/oauth/usage".into() }
        );
        assert_eq!(
            split_url("http://127.0.0.1:8080").unwrap(),
            Target { secure: false, host: "127.0.0.1".into(), port: 8080, path: "/".into() }
        );
        for bad in ["ftp://example.com/", "https://", "https://user@example.com/", "http://host:99999/", "https://:1/"]
        {
            assert!(split_url(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn sends_headers_and_reads_status_body_and_retry_after() {
        let server = FakeServer::start(
            "/path?q=1",
            "HTTP/1.1 429 Too Many Requests\r\nRetry-After: 120\r\nContent-Length: 4\r\nConnection: close\r\n\r\nbusy",
        );
        let response = get(&server.url, "NORN-test/1", &[("X-One", "a b"), ("X-Two", "c")]).unwrap();
        assert_eq!(response.status, 429);
        assert_eq!(response.retry_after.as_deref(), Some("120"));
        assert_eq!(response.body, b"busy");
        let head = server.request_head();
        assert!(head.starts_with("GET /path?q=1 HTTP/1.1\r\n"), "{head}");
        assert!(head.contains("User-Agent: NORN-test/1\r\n"), "{head}");
        assert!(head.contains("X-One: a b\r\n"), "{head}");
        assert!(head.contains("X-Two: c\r\n"), "{head}");
    }

    #[test]
    fn missing_retry_after_is_none() {
        let server = FakeServer::start("/", "HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{}");
        let response = get(&server.url, "NORN-test/1", &[]).unwrap();
        assert_eq!(response.status, 200);
        assert_eq!(response.retry_after, None);
        assert_eq!(response.body, b"{}");
        server.request_head();
    }

    #[test]
    fn rejects_header_injection() {
        assert!(get("http://127.0.0.1:1/", "a", &[("X", "a\r\nY: b")]).is_err());
        assert!(get("http://127.0.0.1:1/", "a", &[("X: Y", "a")]).is_err());
    }
}
