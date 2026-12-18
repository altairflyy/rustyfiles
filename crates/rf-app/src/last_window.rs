//! What happens when the last main window is gone: the app ends, or stays in the notification area. Also looked at again when a
//! second launch's request (see `rf_win::handover`) held back a quit and then left no window open (GitHub issue 15).

use gpui_kit::App;

/// `RUSTYFILES_GPU_LOG=1`: a line every five seconds with this process's dedicated and shared GPU memory, so the tray
/// process's figure (about 590 MB dedicated with no window open, measured 2026-12-19) can be watched across opening a folder
/// of pictures and closing to the tray, and compared with a run where caches are cleared. Off unless asked: no thread, no
/// DXGI factory, nothing in the log.
pub(crate) fn start_gpu_log() {
    if std::env::var_os("RUSTYFILES_GPU_LOG").is_none() {
        return;
    }
    let _ = std::thread::Builder::new().name("gpu-log".into()).spawn(|| {
        let started = std::time::Instant::now();
        loop {
            log_gpu(&format!("gpu: +{}s", started.elapsed().as_secs()));
            std::thread::sleep(std::time::Duration::from_secs(5));
        }
    });
}

fn log_gpu(when: &str) {
    if std::env::var_os("RUSTYFILES_GPU_LOG").is_none() {
        return;
    }
    match rf_win::memory::gpu_memory() {
        Some(g) => log::info!("{when}: dedicated {} MB, shared {} MB", mb(g.dedicated), mb(g.shared)),
        None => log::info!("{when}: DXGI would not say"),
    }
}

fn mb(bytes: u64) -> u64 {
    bytes / (1024 * 1024)
}

/// What to do once no main window is open any more.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Next {
    /// A main window, desktop preview or HyperSearch still needs the process to stay open.
    Nothing,
    /// The app stays in the notification area: the settings are saved, the process lives on.
    StayInBackground,
    /// The app ends (once running copies and moves are done).
    Quit,
}

/// An open foreground surface cancels a normal last-window exit. An explicit Exit is
/// allowed to close HyperSearch too, even if it is still registered on this dispatch.
pub(crate) fn persistent_window_open(cx: &App, quitting: bool) -> bool {
    crate::workspace::any_main_window(cx)
        || crate::shell::desktop::window_open(cx)
        || (!quitting && crate::quick_search::window_open(cx))
}

/// The decision, from the facts only. The switcher preview is one window shown once: it never stays in the notification area.
fn next(window_open: bool, run_in_background: bool, quitting: bool, switcher_preview: bool) -> Next {
    if window_open {
        Next::Nothing
    } else if run_in_background && !quitting && !switcher_preview {
        Next::StayInBackground
    } else {
        Next::Quit
    }
}

/// Run when a window closes, and again when a request from a second launch has been acted on while a quit was held back. Windows
/// left behind (menus, flyouts) go with the last main window, so the process cannot linger with nothing on the screen.
pub(crate) fn settle(cx: &mut App, switcher_preview: bool) {
    let quitting = crate::background::quitting();
    let background = cx.global::<crate::settings::Settings>().run_in_background;
    // A text menu can be a separate popup while HyperSearch is the only app window.
    let what = next(persistent_window_open(cx, quitting), background, quitting, switcher_preview || crate::background::one_shot());
    if what == Next::Nothing {
        return;
    }
    // (issue 3699: a window that was slow to go leaves a line that says how slow, with the steps' own lines before it)
    if let Some(took) = crate::workspace::close_took().filter(|t| t.as_millis() >= 300) {
        log::warn!("close: the last window was gone {} ms after it was asked to close", took.as_millis());
    }
    // The window that was shown for a request from another process has gone within moments: that was the close the request raced
    // with (see `workspace::take_recent_request`), not the user's. The request gets a window of its own.
    if !switcher_preview && !crate::background::one_shot() && !crate::background::quitting() && crate::workspace::take_recent_request() {
        log::info!("last window: the window that served a request closed at once; opening another one for it");
        if crate::open_main_window_in_front_with_start(crate::workspace::WindowStart::Default, None, cx).is_some() {
            return;
        }
    }
    crate::hover_tip::shutdown(cx);
    // menus / flyouts left behind go too
    for w in cx.windows() {
        let _ = w.update(cx, |_, window, _| window.remove_window());
    }
    match what {
        Next::StayInBackground => {
            log_gpu("gpu: last window closed, staying in the tray");
            crate::activate_main_services(cx);
            cx.global::<crate::settings::Settings>().save_in_background();
            // The pages the last window's folder, pictures and image cache filled stay in the working set until Windows is short of
            // memory, so the tray process idled at that window's peak instead of the small figure it promises (the same cause as
            // DirectLook's issue 440). With no window opened again for a while they go back; the 20 s is DirectLook's.
            cx.spawn(async move |cx| {
                cx.background_executor().timer(std::time::Duration::from_secs(20)).await;
                let still_idle = cx.update(|cx| !persistent_window_open(cx, crate::background::quitting()));
                if still_idle {
                    log_gpu("gpu: 20 s in the tray, before the working set trim");
                    cx.background_executor().spawn(async { rf_win::memory::trim_working_set() }).await;
                    log_gpu("gpu: 20 s in the tray, after the working set trim");
                }
            })
            .detach();
        }
        _ => crate::quit_when_idle(cx),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gpu_bytes_read_as_whole_megabytes() {
        assert_eq!(mb(0), 0);
        assert_eq!(mb(590 * 1024 * 1024 + 999), 590);
    }

    #[test]
    fn an_open_window_keeps_the_app_whatever_else_is_set() {
        for background in [false, true] {
            for quitting in [false, true] {
                assert_eq!(next(true, background, quitting, false), Next::Nothing);
            }
        }
    }

    #[test]
    fn no_window_ends_the_app_unless_it_is_to_stay_in_the_notification_area() {
        assert_eq!(next(false, false, false, false), Next::Quit);
        assert_eq!(next(false, true, false, false), Next::StayInBackground);
        // the tray's own "quit" is on its way: the app ends
        assert_eq!(next(false, true, true, false), Next::Quit);
        // the switcher preview is shown once and ends
        assert_eq!(next(false, true, false, true), Next::Quit);
    }
}
