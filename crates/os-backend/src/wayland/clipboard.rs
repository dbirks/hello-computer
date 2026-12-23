//! Clipboard routes for pasting text the keyboard layout cannot type.
//!
//! `type_text` types every character through the keyboard when it can. When
//! a character has no keyboard route, the whole string goes through the
//! clipboard instead: the current selection is saved, the text is offered as
//! `text/plain;charset=utf-8`, the paste combo is pressed, the selection
//! transfer is answered, and the saved selection is restored. Clipboard
//! content is never logged, traced, or written anywhere; the routes only
//! move it between the session and the clipboard.

use std::time::Duration;

use agent_types::BackendError;

/// The mime type the pasted text is offered as.
pub(super) const PASTE_MIME: &str = "text/plain;charset=utf-8";

/// The saved clipboard may not grow past this many bytes in total, across
/// all of its mime types.
pub(super) const SAVE_LIMIT: usize = 10 * 1024 * 1024;

/// How long a paste waits for its selection transfer to complete. The wait
/// is for the transfer itself, never a fixed sleep; past the limit the paste
/// restores and returns rather than leaving the text on the clipboard.
pub(super) const TRANSFER_TIMEOUT: Duration = Duration::from_secs(2);

/// How quiet the selection must be before the paste restores. The target
/// app's reads arrive in bursts around the ownership change, and a read
/// that lands after an early restore fetches the restored clipboard instead
/// of the pasted text. After the paste's own transfer was served, the wait
/// continues while transfers keep arriving and ends once this long passes
/// with none, so the restore only happens once every read is answered.
pub(super) const SETTLE: Duration = Duration::from_millis(300);

/// One offered selection: the full content of a single mime type.
#[derive(Clone)]
pub(super) struct SelectionContent {
    pub(super) mime_type: String,
    pub(super) data: Vec<u8>,
}

impl SelectionContent {
    /// The pasted text as its utf-8 selection content.
    pub(super) fn text(text: &str) -> Self {
        Self {
            mime_type: PASTE_MIME.to_owned(),
            data: text.as_bytes().to_vec(),
        }
    }
}

/// A desktop route that moves clipboard content in and out of a started
/// session. An implementation keeps answering selection transfers for as
/// long as it owns the selection, so a restored selection stays readable by
/// whatever reads it next.
#[async_trait::async_trait]
pub(super) trait ClipboardRoute: Send + Sync {
    /// The mime types the current selection owner offers; empty when nobody
    /// owns the clipboard.
    async fn owner_mime_types(&self) -> Result<Vec<String>, BackendError>;

    /// The full content of the current selection for one mime type.
    async fn read_selection(&self, mime_type: &str) -> Result<Vec<u8>, BackendError>;

    /// Take ownership of the selection, offering `content` for every mime
    /// type in it.
    async fn set_selection(&self, content: Vec<SelectionContent>) -> Result<(), BackendError>;

    /// Give up ownership of the selection.
    async fn clear_selection(&self) -> Result<(), BackendError>;

    /// Whether this session still owns the selection. It turns false once
    /// someone else took the clipboard, so a paste does not restore over
    /// what the user put there meanwhile.
    fn owns_selection(&self) -> bool;

    /// Whether the selection transfer for `mime_type` was served within
    /// `timeout` and the selection activity settled afterwards. The route
    /// answers transfers itself; this reports whether the paste's transfer
    /// completed in time. See `SETTLE` for why the answer waits for quiet.
    async fn wait_transfer_settled(&self, mime_type: &str, timeout: Duration) -> bool;
}

/// The clipboard as a paste found it: the whole selection, or `None` when
/// nobody owned it.
type Saved = Option<Vec<SelectionContent>>;

/// Types `text` through the clipboard: save the current selection, offer the
/// text, press the paste combo, wait for the transfer, and restore. The
/// saved selection is only restored while this session still owns the
/// clipboard; when the user changed it meanwhile, theirs stays and nothing
/// is restored. Our text never remains on the clipboard after this returns,
/// even when the paste combo or the transfer fails.
pub(super) async fn paste_text<F, Fut>(
    route: &dyn ClipboardRoute,
    text: &str,
    press_paste: F,
) -> Result<(), BackendError>
where
    F: FnOnce() -> Fut,
    Fut: std::future::Future<Output = Result<(), BackendError>>,
{
    // Save before touching the clipboard: a clipboard that cannot be saved
    // completely refuses the whole call without offering anything.
    let saved = save_selection(route).await?;
    route
        .set_selection(vec![SelectionContent::text(text)])
        .await?;
    let typed = async {
        press_paste().await?;
        // The wait is for the target reading our text and for its reads to
        // settle, so the restore never races the paste. A transfer that
        // never arrives means the app never took the text (the paste combo
        // went nowhere or no field was focused), so the call fails after
        // the restore instead of reporting a typing that never happened.
        if !route
            .wait_transfer_settled(PASTE_MIME, TRANSFER_TIMEOUT)
            .await
        {
            return Err(BackendError::Input(
                "cannot paste into this app: it did not take the text".into(),
            ));
        }
        Ok(())
    }
    .await;
    let restored = restore_selection(route, saved).await;
    merge_errors(typed, restored)
}

/// Reads the whole current selection. A clipboard larger than `SAVE_LIMIT`
/// or a failed read cannot be restored afterwards, so it refuses the paste
/// with the reason instead of typing over an unrestorable clipboard.
async fn save_selection(route: &dyn ClipboardRoute) -> Result<Saved, BackendError> {
    let mime_types = route.owner_mime_types().await?;
    if mime_types.is_empty() {
        return Ok(None);
    }
    let mut content = Vec::with_capacity(mime_types.len());
    let mut total = 0usize;
    for mime_type in mime_types {
        let data = route.read_selection(&mime_type).await?;
        total += data.len();
        if total > SAVE_LIMIT {
            return Err(BackendError::Input(format!(
                "cannot paste text the keyboard layout cannot type: the clipboard holds more than {} MB and cannot be saved for restore",
                SAVE_LIMIT / (1024 * 1024)
            )));
        }
        content.push(SelectionContent { mime_type, data });
    }
    Ok(Some(content))
}

/// Puts the clipboard back: the saved selection while this session still
/// owns it, an empty clipboard when the paste found none, and nothing at all
/// when the user took the clipboard meanwhile.
async fn restore_selection(route: &dyn ClipboardRoute, saved: Saved) -> Result<(), BackendError> {
    if !route.owns_selection() {
        return Ok(());
    }
    match saved {
        Some(content) => route.set_selection(content).await,
        None => route.clear_selection().await,
    }
}

fn merge_errors(
    primary: Result<(), BackendError>,
    cleanup: Result<(), BackendError>,
) -> Result<(), BackendError> {
    match (primary, cleanup) {
        (Ok(()), Ok(())) => Ok(()),
        (Err(error), Ok(())) | (Ok(()), Err(error)) => Err(error),
        (Err(primary), Err(cleanup)) => Err(BackendError::Input(format!(
            "{primary}; clipboard restore also failed: {cleanup}"
        ))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    /// A clipboard route backed by plain in-memory state, standing in for
    /// the portal and Mutter routes in the unit tests.
    struct FakeRoute {
        owner: Vec<(String, Vec<u8>)>,
        state: std::sync::Mutex<FakeState>,
        served: Arc<std::sync::Mutex<Vec<String>>>,
        serve_on_set: bool,
    }

    #[derive(Default)]
    struct FakeState {
        content: Vec<SelectionContent>,
        owns: bool,
    }

    impl FakeRoute {
        fn new(owner: Vec<(String, Vec<u8>)>) -> Self {
            Self {
                owner,
                state: std::sync::Mutex::new(FakeState::default()),
                served: Arc::new(std::sync::Mutex::new(Vec::new())),
                serve_on_set: true,
            }
        }

        fn with_serve_on_set(mut self, serve: bool) -> Self {
            self.serve_on_set = serve;
            self
        }

        fn content(&self) -> Vec<SelectionContent> {
            self.state
                .lock()
                .unwrap_or_else(|error| error.into_inner())
                .content
                .clone()
        }
    }

    #[async_trait::async_trait]
    impl ClipboardRoute for FakeRoute {
        async fn owner_mime_types(&self) -> Result<Vec<String>, BackendError> {
            Ok(self.owner.iter().map(|(mime, _)| mime.clone()).collect())
        }

        async fn read_selection(&self, mime_type: &str) -> Result<Vec<u8>, BackendError> {
            self.owner
                .iter()
                .find(|(mime, _)| mime == mime_type)
                .map(|(_, data)| data.clone())
                .ok_or_else(|| BackendError::Input("no such mime type".into()))
        }

        async fn set_selection(&self, content: Vec<SelectionContent>) -> Result<(), BackendError> {
            {
                let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
                state.content = content;
                state.owns = true;
            }
            if self.serve_on_set {
                self.served
                    .lock()
                    .unwrap_or_else(|error| error.into_inner())
                    .push(PASTE_MIME.to_owned());
            }
            Ok(())
        }

        async fn clear_selection(&self) -> Result<(), BackendError> {
            let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            state.content = Vec::new();
            state.owns = false;
            Ok(())
        }

        fn owns_selection(&self) -> bool {
            self.state
                .lock()
                .unwrap_or_else(|error| error.into_inner())
                .owns
        }

        async fn wait_transfer_settled(&self, mime_type: &str, _timeout: Duration) -> bool {
            self.served
                .lock()
                .unwrap_or_else(|error| error.into_inner())
                .iter()
                .any(|served| served == mime_type)
        }
    }

    /// A route whose owner changed mid-paste: the session no longer owns the
    /// selection once the paste combo was pressed.
    struct StolenRoute {
        inner: FakeRoute,
    }

    #[async_trait::async_trait]
    impl ClipboardRoute for StolenRoute {
        async fn owner_mime_types(&self) -> Result<Vec<String>, BackendError> {
            self.inner.owner_mime_types().await
        }

        async fn read_selection(&self, mime_type: &str) -> Result<Vec<u8>, BackendError> {
            self.inner.read_selection(mime_type).await
        }

        async fn set_selection(&self, content: Vec<SelectionContent>) -> Result<(), BackendError> {
            // Offering our text succeeds (the session owns the clipboard
            // for a moment); the owner check then reports it stolen.
            self.inner.set_selection(content).await
        }

        async fn clear_selection(&self) -> Result<(), BackendError> {
            self.inner.clear_selection().await
        }

        fn owns_selection(&self) -> bool {
            false
        }

        async fn wait_transfer_settled(&self, mime_type: &str, timeout: Duration) -> bool {
            self.inner.wait_transfer_settled(mime_type, timeout).await
        }
    }

    fn no_press() -> impl FnOnce() -> std::future::Ready<Result<(), BackendError>> {
        || std::future::ready(Ok(()))
    }

    #[tokio::test]
    async fn paste_restores_the_saved_selection() {
        let route = FakeRoute::new(vec![("text/plain".to_owned(), b"user text".to_vec())]);
        paste_text(&route, "Grüße", no_press()).await.unwrap();
        let content = route.content();
        assert_eq!(content.len(), 1);
        assert_eq!(content[0].mime_type, "text/plain");
        assert_eq!(content[0].data, b"user text");
    }

    #[tokio::test]
    async fn paste_clears_a_clipboard_nobody_owned() {
        let route = FakeRoute::new(Vec::new());
        paste_text(&route, "Grüße", no_press()).await.unwrap();
        assert!(route.content().is_empty());
        assert!(!route.owns_selection());
    }

    #[tokio::test]
    async fn paste_keeps_a_clipboard_the_user_changed_meantime() {
        let route = StolenRoute {
            inner: FakeRoute::new(vec![("text/plain".to_owned(), b"user text".to_vec())]),
        };
        paste_text(&route, "Grüße", no_press()).await.unwrap();
        // The session no longer owns the clipboard, so the restore was
        // skipped: the saved user text was never put back over it.
        assert!(!route.owns_selection());
        let content = route.inner.content();
        assert_eq!(content.len(), 1);
        assert_eq!(content[0].mime_type, PASTE_MIME);
    }

    #[tokio::test]
    async fn paste_refuses_a_clipboard_beyond_the_size_limit() {
        let oversized = vec![("image/png".to_owned(), vec![0u8; SAVE_LIMIT + 1])];
        let route = FakeRoute::new(oversized);
        let error = paste_text(&route, "Grüße", no_press()).await.unwrap_err();
        assert!(error.to_string().contains("cannot be saved for restore"));
        // Nothing was offered: the clipboard was not touched.
        assert!(route.content().is_empty());
    }

    /// A route that advertises a selection it cannot read back, standing
    /// in for a clipboard whose content is gone or unreadable.
    struct UnreadableRoute {
        offered: Arc<std::sync::Mutex<Vec<SelectionContent>>>,
    }

    #[async_trait::async_trait]
    impl ClipboardRoute for UnreadableRoute {
        async fn owner_mime_types(&self) -> Result<Vec<String>, BackendError> {
            Ok(vec![PASTE_MIME.to_owned()])
        }

        async fn read_selection(&self, _mime_type: &str) -> Result<Vec<u8>, BackendError> {
            Err(BackendError::Input("selection could not be read".into()))
        }

        async fn set_selection(&self, content: Vec<SelectionContent>) -> Result<(), BackendError> {
            // Record what was offered so the test can prove nothing was.
            *self
                .offered
                .lock()
                .unwrap_or_else(|error| error.into_inner()) = content;
            Ok(())
        }

        async fn clear_selection(&self) -> Result<(), BackendError> {
            Ok(())
        }

        fn owns_selection(&self) -> bool {
            true
        }

        async fn wait_transfer_settled(&self, _mime_type: &str, _timeout: Duration) -> bool {
            true
        }
    }

    #[tokio::test]
    async fn paste_refuses_a_clipboard_it_cannot_read() {
        // A clipboard whose content cannot be read back cannot be restored
        // afterwards, so the paste refuses the whole string before it
        // offers anything.
        let offered = Arc::new(std::sync::Mutex::new(Vec::new()));
        let route = UnreadableRoute {
            offered: Arc::clone(&offered),
        };
        let error = paste_text(&route, "Grüße", no_press()).await.unwrap_err();
        assert!(error.to_string().contains("selection could not be read"));
        assert!(
            offered
                .lock()
                .unwrap_or_else(|error| error.into_inner())
                .is_empty()
        );
    }

    #[tokio::test]
    async fn paste_restores_after_a_failed_press() {
        let route = FakeRoute::new(vec![("text/plain".to_owned(), b"user text".to_vec())]);
        let result = paste_text(&route, "Grüße", || {
            std::future::ready(Err(BackendError::Input("paste combo failed".into())))
        })
        .await;
        assert!(result.is_err());
        let content = route.content();
        assert_eq!(content.len(), 1);
        assert_eq!(content[0].data, b"user text");
    }

    #[tokio::test]
    async fn paste_restores_when_the_transfer_is_never_served() {
        // A transfer that never arrives means the app never took the text:
        // the call must fail, and the saved selection must still be put
        // back rather than left as the pasted text.
        let route = FakeRoute::new(vec![("text/plain".to_owned(), b"user text".to_vec())])
            .with_serve_on_set(false);
        let error = paste_text(&route, "Grüße", no_press()).await.unwrap_err();
        assert!(error.to_string().contains("cannot paste into this app"));
        let content = route.content();
        assert_eq!(content.len(), 1);
        assert_eq!(content[0].data, b"user text");
    }
}
