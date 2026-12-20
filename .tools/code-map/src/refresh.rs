//! バックグラウンドでの定期スキャン。
//!
//! 保証: UI スレッドは走査を待たない。結果は `Message` として届き、UI は受信したものだけを反映する。
//! 保証: `Refresher` を破棄するとスキャン用スレッドは次の待機明けに終了する。
//! 保証: 走査中に溜まった手動更新の要求は 1 回の再スキャンにまとめる。
//! 非保証: 走査中にファイルが書き換わった場合、その回の結果は時点が混ざる可能性がある。

use crate::model::Snapshot;
use crate::scan;
use eframe::egui;
use std::io;
use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender, TryRecvError};
use std::thread;
use std::time::Duration;

/// スキャン結果または失敗理由。
pub enum Message {
    Snapshot(Box<Snapshot>),
    Failed(String),
}

/// 定期スキャンのハンドル。
pub struct Refresher {
    trigger: Sender<()>,
    inbox: Receiver<Message>,
}

impl Refresher {
    /// 即座に 1 回スキャンし、その後 `interval` ごとに再スキャンするスレッドを起動する。
    /// 結果が届くたびに `wake` で UI の再描画を要求する。スレッドを起動できなければ `Err`。
    pub fn spawn(root: PathBuf, interval: Duration, wake: egui::Context) -> io::Result<Self> {
        let (trigger, trigger_rx) = mpsc::channel::<()>();
        let (outbox, inbox) = mpsc::channel::<Message>();
        thread::Builder::new()
            .name("code-map-scan".to_string())
            .spawn(move || {
                loop {
                    let message = match scan::scan(&root) {
                        Ok(snapshot) => Message::Snapshot(Box::new(snapshot)),
                        Err(err) => Message::Failed(err.to_string()),
                    };
                    if outbox.send(message).is_err() {
                        return;
                    }
                    wake.request_repaint();
                    match trigger_rx.recv_timeout(interval) {
                        Ok(()) => {
                            // 走査中に溜まった手動更新要求は、まとめて 1 回の走査で応える。
                            if !drain_pending(&trigger_rx) {
                                return;
                            }
                        }
                        Err(RecvTimeoutError::Timeout) => {}
                        Err(RecvTimeoutError::Disconnected) => return,
                    }
                }
            })
            .map(|_| Self { trigger, inbox })
    }

    /// 次の待機を待たずに再スキャンを要求する。スレッドが終了済みなら何もしない。
    pub fn request_now(&self) {
        self.trigger.send(()).ok();
    }

    /// 届いている結果を 1 件取り出す。無ければ `None`。
    pub fn try_recv(&self) -> Option<Message> {
        self.inbox.try_recv().ok()
    }
}

/// 溜まっている手動更新要求を捨てる。送信側（`Refresher`）が破棄済みなら `false`。
fn drain_pending(rx: &Receiver<()>) -> bool {
    loop {
        match rx.try_recv() {
            Ok(()) => {}
            Err(TryRecvError::Empty) => return true,
            Err(TryRecvError::Disconnected) => return false,
        }
    }
}
