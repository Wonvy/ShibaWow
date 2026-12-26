//! HTTPS 下载。Windows 用系统的 WinHTTP（跟随系统代理），其他系统用自带的 curl。
use crate::app::E;

/// 每收到一段就交给 sink；sink 返回错误就停止。
type Sink<'a> = &'a mut dyn FnMut(&[u8]) -> Result<(), E>;

pub fn text(url: &str) -> Result<String, E> {
    let mut data = Vec::new();
    get(url, &mut |part| {
        data.extend_from_slice(part);
        if data.len() > 32 << 20 { Err(E::Net) } else { Ok(()) }
    })?;
    String::from_utf8(data).map_err(|_| E::Net)
}

fn status(code: u32) -> Result<(), E> {
    match code {
        200 => Ok(()),
        403 | 429 => Err(E::Limit),
        _ => Err(E::Net),
    }
}

#[cfg(windows)]
pub fn get(url: &str, sink: Sink) -> Result<(), E> {
    use crate::win::wide;
    use std::ptr::{null, null_mut};
    use windows_sys::Win32::Networking::WinHttp::*;
    struct H(*mut core::ffi::c_void);
    impl Drop for H {
        fn drop(&mut self) {
            unsafe { WinHttpCloseHandle(self.0) };
        }
    }
    let own = |h: *mut core::ffi::c_void| if h.is_null() { Err(E::Net) } else { Ok(H(h)) };
    let yes = |ok: i32| if ok == 0 { Err(E::Net) } else { Ok(()) };
    let (host, path) = url.strip_prefix("https://").and_then(|u| u.split_once('/')).ok_or(E::Net)?;
    unsafe {
        let s = own(WinHttpOpen(wide("ShibaWow").as_ptr(), WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY, null(), null(), 0))?;
        WinHttpSetTimeouts(s.0, 15000, 15000, 30000, 30000);
        let gzip = WINHTTP_DECOMPRESSION_FLAG_GZIP | WINHTTP_DECOMPRESSION_FLAG_DEFLATE;
        WinHttpSetOption(s.0, WINHTTP_OPTION_DECOMPRESSION, &gzip as *const u32 as _, 4);
        let c = own(WinHttpConnect(s.0, wide(host).as_ptr(), 443, 0))?;
        let (verb, path) = (wide("GET"), wide(&format!("/{path}")));
        let r = own(WinHttpOpenRequest(c.0, verb.as_ptr(), path.as_ptr(), null(), null(), null(), WINHTTP_FLAG_SECURE))?;
        yes(WinHttpSendRequest(r.0, null(), 0, null(), 0, 0, 0))?;
        yes(WinHttpReceiveResponse(r.0, null_mut()))?;
        let (mut code, mut size) = (0u32, 4u32);
        let what = WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER;
        yes(WinHttpQueryHeaders(r.0, what, null(), &mut code as *mut u32 as _, &mut size, null_mut()))?;
        status(code)?;
        let mut part = vec![0u8; 1 << 16];
        loop {
            let mut n = 0;
            yes(WinHttpReadData(r.0, part.as_mut_ptr() as _, part.len() as u32, &mut n))?;
            if n == 0 {
                return Ok(());
            }
            sink(&part[..n as usize])?;
        }
    }
}

#[cfg(not(windows))]
pub fn get(url: &str, sink: Sink) -> Result<(), E> {
    use std::io::Read;
    use std::process::{Command, Stdio};
    let mut c = Command::new("curl");
    c.args(["-sSL", "--compressed", "--proto", "=https", "--proto-redir", "=https", "--connect-timeout", "15"]);
    c.args(["--speed-limit", "1", "--speed-time", "30", "-A", "ShibaWow", "-f", "-w", "%{stderr}\n%{http_code}"]);
    #[cfg(target_os = "macos")]
    if let Some(p) = system_proxy() {
        c.args(["-x", &p]);
    }
    let mut child = c.arg("--").arg(url).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().map_err(|_| E::Fail("curl".into()))?;
    let mut out = child.stdout.take().unwrap();
    let mut part = vec![0u8; 1 << 16];
    let done = loop {
        match out.read(&mut part) {
            Ok(0) => break Ok(()),
            Ok(n) => {
                if let Err(e) = sink(&part[..n]) {
                    break Err(e);
                }
            }
            Err(_) => break Err(E::Net),
        }
    };
    if done.is_err() {
        let _ = child.kill();
    }
    let end = child.wait_with_output().map_err(|_| E::Net)?;
    done?;
    let log = String::from_utf8_lossy(&end.stderr);
    status(log.lines().last().and_then(|l| l.trim().parse().ok()).unwrap_or(0))?;
    if end.status.success() { Ok(()) } else { Err(E::Net) }
}

/// curl 不会读 macOS 的系统代理，这里替它读。
#[cfg(target_os = "macos")]
fn system_proxy() -> Option<String> {
    let out = std::process::Command::new("/usr/sbin/scutil").arg("--proxy").output().ok()?;
    let text = String::from_utf8_lossy(&out.stdout).into_owned();
    let get = |k: &str| text.lines().filter_map(|l| l.split_once(" : ")).find(|l| l.0.trim() == k).map(|l| l.1.trim().to_string());
    (get("HTTPSEnable")? == "1").then_some(())?;
    Some(format!("http://{}:{}", get("HTTPSProxy")?, get("HTTPSPort")?))
}
