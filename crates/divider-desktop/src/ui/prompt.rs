//! SSH prompts from `divider-client` (password, 2FA code, host key, keep-alive offer) as
//! gpui-kit dialogs. The client calls the prompter on its runtime thread; the request crosses
//! to the UI thread over a channel and the dialog resolves the client's future.

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;

use divider_client::{Prompt, PromptKind, Prompter};
use gpui_kit::base::{h_flex, v_flex};
use gpui_kit::component::WindowExt as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::*;
use tokio::sync::oneshot;

/// One question for the user.
pub struct PromptRequest {
    prompt: Prompt,
    reply: oneshot::Sender<Option<String>>,
}

/// A prompter for `Client::connect` and the receiver the UI listens on.
#[must_use]
pub fn channel() -> (Prompter, smol::channel::Receiver<PromptRequest>) {
    let (sender, receiver) = smol::channel::unbounded();
    let prompter: Prompter = Arc::new(move |prompt| {
        let (reply, answer) = oneshot::channel();
        // A closed UI (window gone) answers "cancel".
        let _ = sender.try_send(PromptRequest { prompt, reply });
        Box::pin(async move { answer.await.ok().flatten() })
    });
    (prompter, receiver)
}

type Reply = Rc<RefCell<Option<oneshot::Sender<Option<String>>>>>;

fn answer(reply: &Reply, value: Option<String>) {
    if let Some(sender) = reply.borrow_mut().take() {
        let _ = sender.send(value);
    }
}

/// Opens the dialog for `request` (UI thread). Passwords and codes use a masked field; host
/// keys and the keep-alive offer are yes/no. Closing the dialog cancels.
pub fn show(request: PromptRequest, window: &mut Window, cx: &mut App) {
    let PromptRequest { prompt, reply } = request;
    let reply: Reply = Rc::new(RefCell::new(Some(reply)));
    let text: SharedString = prompt.text.clone().into();
    let title: SharedString = match prompt.kind {
        PromptKind::HostKey => "Unknown host key".into(),
        PromptKind::Password => "Password".into(),
        PromptKind::Code => "Verification code".into(),
        PromptKind::EnableLinger => "Keep sessions running after logout?".into(),
    };
    if prompt.is_secret() {
        let input = cx.new(|cx| InputState::new(window, cx).masked(true));
        let first = std::cell::Cell::new(true);
        window.open_dialog(cx, move |dialog, window, cx| {
            if first.replace(false) {
                input.focus_handle(cx).focus(window, cx);
            }
            let (ok, cancel, close) = (reply.clone(), reply.clone(), reply.clone());
            let (ok_input, enter_input) = (input.clone(), input.clone());
            let enter = reply.clone();
            crate::ui::theme::overlay_dialog(dialog, cx)
                .title(title.clone())
                .child(
                    v_flex()
                        .gap_2()
                        .child(text.clone())
                        .child(Input::new(&input)),
                )
                .on_ok(move |_, _, cx| {
                    answer(&enter, Some(enter_input.read(cx).value().to_string()));
                    true
                })
                .on_cancel(move |_, _, _| {
                    answer(&cancel, None);
                    true
                })
                .on_close(move |_, _, _| answer(&close, None))
                .footer(
                    h_flex()
                        .gap_2()
                        .justify_end()
                        .child(Button::new("prompt-cancel").label("Cancel").on_click({
                            let reply = reply.clone();
                            move |_, window, cx| {
                                answer(&reply, None);
                                window.close_dialog(cx);
                            }
                        }))
                        .child(
                            Button::new("prompt-ok")
                                .primary()
                                .label("Continue")
                                .on_click(move |_, window, cx| {
                                    answer(&ok, Some(ok_input.read(cx).value().to_string()));
                                    window.close_dialog(cx);
                                }),
                        ),
                )
        });
    } else {
        window.open_dialog(cx, move |dialog, _, cx| {
            let (yes, no, cancel, close) =
                (reply.clone(), reply.clone(), reply.clone(), reply.clone());
            crate::ui::theme::overlay_dialog(dialog, cx)
                .title(title.clone())
                .child(text.clone())
                .on_cancel(move |_, _, _| {
                    answer(&cancel, None);
                    true
                })
                .on_close(move |_, _, _| answer(&close, None))
                .footer(
                    h_flex()
                        .gap_2()
                        .justify_end()
                        .child(Button::new("prompt-no").label("No").on_click(
                            move |_, window, cx| {
                                answer(&no, Some("no".into()));
                                window.close_dialog(cx);
                            },
                        ))
                        .child(Button::new("prompt-yes").primary().label("Yes").on_click(
                            move |_, window, cx| {
                                answer(&yes, Some("yes".into()));
                                window.close_dialog(cx);
                            },
                        )),
                )
        });
    }
}
