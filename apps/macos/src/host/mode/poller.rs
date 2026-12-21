//! 中 / 英与 Caps Lock 状态轮询定时器。
//!
//! Caps Lock 的变化不会作为普通按键送到输入法，且单击 / 双击 Shift 需要等待窗口超时确认，
//! 在输入法激活期间用主线程 `NSTimer` 轮询并在模式变化时触发右上角 OSD 与待定 Shift 结算。

use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2::{MainThreadMarker, MainThreadOnly, define_class, msg_send, sel};
use objc2_foundation::{NSObject, NSObjectProtocol, NSTimer};

/// 平时只需低频轮询 Caps Lock；有第一下 Shift 等待双击时临时加快。
const IDLE_POLL_INTERVAL: f64 = 0.25;
const SHIFT_POLL_INTERVAL: f64 = 0.05;

pub struct ModePoller {
    /// 轮询定时器；未激活时为 `None`。
    timer: Option<Retained<NSTimer>>,

    /// 正在等待双击 Shift，轮询临时加快。
    fast_poll: bool,

    /// 输入法激活中：决定 Caps Lock / 双击 Shift 轮询定时器开不开。
    active: bool,

    mtm: MainThreadMarker,
}

impl ModePoller {
    pub fn new(mtm: MainThreadMarker) -> Self {
        Self {
            timer: None,
            fast_poll: false,
            active: false,
            mtm,
        }
    }

    /// 输入法激活：开始轮询 Caps Lock 与待定 Shift。
    pub fn activate(&mut self) {
        self.active = true;
        self.start_poll_timer();
    }

    /// 输入法停用：停止轮询。
    pub fn deactivate(&mut self) {
        if let Some(timer) = self.timer.take() {
            timer.invalidate();
        }
        self.active = false;
        self.fast_poll = false;
    }

    /// 只在等待第二下 Shift 时使用 50 ms；其余时间恢复 250 ms。
    pub fn set_fast_poll(&mut self, fast: bool) {
        if self.fast_poll == fast {
            return;
        }
        self.fast_poll = fast;
        if self.timer.is_some() {
            self.restart_poll_timer();
        }
    }

    fn start_poll_timer(&mut self) {
        if self.timer.is_some() || !self.active {
            return;
        }
        let interval = if self.fast_poll {
            SHIFT_POLL_INTERVAL
        } else {
            IDLE_POLL_INTERVAL
        };
        let target = ModeMonitor::new(self.mtm);
        let timer = unsafe {
            NSTimer::scheduledTimerWithTimeInterval_target_selector_userInfo_repeats(
                interval,
                &target,
                sel!(tick:),
                None,
                true,
            )
        };
        self.timer = Some(timer);
    }

    fn restart_poll_timer(&mut self) {
        if let Some(timer) = self.timer.take() {
            timer.invalidate();
        }
        self.start_poll_timer();
    }
}

define_class!(
    // SAFETY: NSObject 没有子类化要求；没有实现 Drop。
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[ivars = ()]
    struct ModeMonitor;

    impl ModeMonitor {
        #[unsafe(method(tick:))]
        fn tick(&self, _timer: Option<&AnyObject>) {
            let switched = crate::host::with(|h| {
                let switched = h.resolve_pending_shift();
                h.refresh_mode_ui();
                switched
            })
            .unwrap_or(false);
            if switched {
                crate::imk::commit_pending_after_switch();
            }
        }
    }

    unsafe impl NSObjectProtocol for ModeMonitor {}
);

impl ModeMonitor {
    fn new(mtm: MainThreadMarker) -> Retained<Self> {
        let this = mtm.alloc::<Self>().set_ivars(());
        unsafe { msg_send![super(this), init] }
    }
}
