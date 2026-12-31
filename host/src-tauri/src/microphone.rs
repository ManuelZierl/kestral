//! Microphone permission for the desktop shell webview.
//!
//! The engines decide capture through a host callback: WebKitGTK denies every
//! request nobody handles, and WebView2 shows its own prompt and stores the
//! answer in the webview profile. Kestral answers instead, only for the shell
//! document and only right after the owner pressed Dictate, or Start for a voice
//! conversation. Nothing is stored,
//! so no grant outlives the running webview. Sandboxed app frames are refused
//! by the engine's permissions policy before they reach this callback.
//!
//! macOS is not covered: wry answers capture requests itself there.
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};
use tauri::Url;

/// Time for the engine to raise its request after the press.
const ARMED_FOR: Duration = Duration::from_secs(10);

/// A single-use permission, armed by that press and spent by one engine request.
#[derive(Default)]
pub(crate) struct MicrophoneGate(Mutex<Option<Instant>>);

impl MicrophoneGate {
    pub(crate) fn arm(&self, now: Instant) {
        *self.0.lock().unwrap_or_else(PoisonError::into_inner) = Some(now + ARMED_FOR);
    }

    /// Answer one audio-only request from the document at `requester`.
    #[cfg_attr(target_os = "macos", allow(dead_code))]
    fn admit(&self, shell: &Url, requester: &str, now: Instant) -> bool {
        if !same_origin(shell, requester) {
            return false;
        }
        let armed = self.0.lock().unwrap_or_else(PoisonError::into_inner).take();
        armed.is_some_and(|until| now < until)
    }
}

// `Url::origin` is opaque for the `tauri` scheme, so compare the parts.
#[cfg_attr(target_os = "macos", allow(dead_code))]
fn same_origin(shell: &Url, requester: &str) -> bool {
    Url::parse(requester).is_ok_and(|requester| {
        requester.scheme() == shell.scheme()
            && requester.host_str() == shell.host_str()
            && requester.port_or_known_default() == shell.port_or_known_default()
    })
}

/// The origin `WebviewUrl::App` resolves to for the main window.
#[cfg(any(target_os = "linux", windows))]
fn shell_url(config: &tauri::Config) -> Url {
    if let (true, Some(url)) = (tauri::is_dev(), &config.build.dev_url) {
        return url.clone();
    }
    let packaged = if cfg!(windows) {
        "http://tauri.localhost"
    } else {
        "tauri://localhost"
    };
    Url::parse(packaged).expect("the packaged shell URL is valid")
}

#[cfg(target_os = "linux")]
pub(crate) fn guard(
    window: &tauri::WebviewWindow,
    gate: std::sync::Arc<MicrophoneGate>,
) -> tauri::Result<()> {
    use webkit2gtk::{
        glib::prelude::Cast, PermissionRequestExt, SettingsExt, UserMediaPermissionRequest,
        UserMediaPermissionRequestExt, WebViewExt,
    };

    let shell = shell_url(tauri::Manager::config(window));
    window.with_webview(move |platform| {
        let webview = platform.inner();
        if let Some(settings) = WebViewExt::settings(&webview) {
            // On by default only in newer WebKitGTK releases.
            settings.set_enable_media_stream(true);
        }
        webview.connect_permission_request(move |webview, request| {
            let Some(media) = request.downcast_ref::<UserMediaPermissionRequest>() else {
                // Everything else keeps WebKitGTK's default: denied.
                return false;
            };
            // WebKitGTK names no requester. Only a frame the shell delegated
            // the microphone to could get here, and the shell delegates none.
            let document = webview.uri().unwrap_or_default();
            if media.is_for_audio_device()
                && !media.is_for_video_device()
                && gate.admit(&shell, &document, Instant::now())
            {
                request.allow();
            } else {
                request.deny();
            }
            true
        });
    })
}

#[cfg(windows)]
pub(crate) fn guard(
    window: &tauri::WebviewWindow,
    gate: std::sync::Arc<MicrophoneGate>,
) -> tauri::Result<()> {
    use webview2_com::{
        take_pwstr,
        Microsoft::Web::WebView2::Win32::{
            ICoreWebView2PermissionRequestedEventArgs3, COREWEBVIEW2_PERMISSION_KIND,
            COREWEBVIEW2_PERMISSION_KIND_MICROPHONE, COREWEBVIEW2_PERMISSION_STATE_ALLOW,
            COREWEBVIEW2_PERMISSION_STATE_DENY,
        },
        PermissionRequestedEventHandler,
    };
    use windows_core::{Interface, PWSTR};

    let shell = shell_url(tauri::Manager::config(window));
    window.with_webview(move |platform| {
        let handler = PermissionRequestedEventHandler::create(Box::new(move |_, args| {
            let Some(args) = args else { return Ok(()) };
            // SAFETY: `args` is live for the callback, every out-pointer
            // outlives its call, and `take_pwstr` frees the returned string.
            unsafe {
                let mut kind = COREWEBVIEW2_PERMISSION_KIND::default();
                args.PermissionKind(&mut kind)?;
                if kind != COREWEBVIEW2_PERMISSION_KIND_MICROPHONE {
                    return Ok(());
                }
                // Deny first: a failure below must not leave WebView2's own
                // prompt, whose answer it would store in the profile.
                args.SetState(COREWEBVIEW2_PERMISSION_STATE_DENY)?;
                args.cast::<ICoreWebView2PermissionRequestedEventArgs3>()?
                    .SetSavesInProfile(false)?;
                let mut origin = PWSTR::null();
                args.Uri(&mut origin)?;
                if gate.admit(&shell, &take_pwstr(origin), Instant::now()) {
                    args.SetState(COREWEBVIEW2_PERMISSION_STATE_ALLOW)?;
                }
            }
            Ok(())
        }));
        let mut token = 0;
        // SAFETY: called on the thread that owns the live controller. Without
        // the handler WebView2 would prompt and store the answer itself.
        let attached = unsafe {
            platform
                .controller()
                .CoreWebView2()
                .and_then(|webview| webview.add_PermissionRequested(&handler, &mut token))
        };
        if let Err(error) = attached {
            eprintln!("microphone permission handler was not attached: {error}");
        }
    })
}

#[cfg(test)]
mod tests;
