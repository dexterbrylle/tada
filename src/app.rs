use std::cell::RefCell;
use std::ffi::c_void;
use std::fs::{self, File, OpenOptions, TryLockError};
use std::io;
use std::path::{Path, PathBuf};
use std::ptr::NonNull;
use std::sync::mpsc::{self, Receiver, Sender};
use std::time::SystemTime;

use block2::RcBlock;
use objc2::rc::{autoreleasepool, Retained};
use objc2::runtime::{NSObject, NSObjectProtocol, ProtocolObject, Sel};
use objc2::{define_class, sel, MainThreadMarker, MainThreadOnly};
use objc2_app_kit::{
    NSAccessibility, NSApplication, NSApplicationActivationPolicy, NSControlStateValueOff,
    NSControlStateValueOn, NSEventModifierFlags, NSEventTrackingRunLoopMode, NSMenu,
    NSMenuDelegate, NSMenuItem, NSStatusBar, NSStatusBarButton, NSVariableStatusItemLength,
    NSWorkspace, NSWorkspaceDidWakeNotification,
};
use objc2_foundation::{NSNotification, NSRunLoop, NSRunLoopCommonModes, NSString, NSTimer};
use objc2_service_management::{SMAppService, SMAppServiceStatus};

use crate::icon::{self, Slot};
use crate::menu::{self, MenuContent};
use crate::model::{self, Row, Vendor};
use crate::refresh::{self, Event, Refresher, Trigger};

thread_local! {
    static APP: RefCell<Option<State>> = const { RefCell::new(None) };
}

#[link(name = "CoreFoundation", kind = "framework")]
extern "C" {
    fn CFRunLoopGetMain() -> *mut c_void;
    fn CFRunLoopAddCommonMode(run_loop: *mut c_void, mode: *const c_void);
    fn CFRunLoopPerformBlock(run_loop: *mut c_void, mode: *const c_void, block: *const c_void);
    fn CFRunLoopWakeUp(run_loop: *mut c_void);
    static kCFRunLoopCommonModes: *const c_void;
}

fn on_main(action: impl Fn() + Send + 'static) {
    let block = RcBlock::new(action);
    // Core Foundation copies the block and delivers it on the main run loop.
    unsafe {
        let main = CFRunLoopGetMain();
        CFRunLoopPerformBlock(main, kCFRunLoopCommonModes, RcBlock::as_ptr(&block).cast());
        CFRunLoopWakeUp(main);
    }
}

fn with_state(action: impl FnOnce(&mut State, MainThreadMarker)) {
    let Some(mtm) = MainThreadMarker::new() else {
        return;
    };
    APP.with_borrow_mut(|state| {
        if let Some(state) = state {
            action(state, mtm);
        }
    });
}

define_class!(
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    struct MenuDelegate;

    unsafe impl NSObjectProtocol for MenuDelegate {}

    unsafe impl NSMenuDelegate for MenuDelegate {
        #[unsafe(method(menuNeedsUpdate:))]
        fn menu_needs_update(&self, _: &NSMenu) {
            // AppKit can request another layout while applying a frame change.
            APP.with(|cell| {
                if let Ok(mut state) = cell.try_borrow_mut() {
                    if let Some(state) = state.as_mut() {
                        state.update_menu(self.mtm(), SystemTime::now());
                    }
                }
            });
        }

        #[unsafe(method(menuWillOpen:))]
        fn menu_will_open(&self, _: &NSMenu) {
            with_state(|state, _| state.open = true);
            // Menu items must be changed outside menuWillOpen.
            on_main(|| {
                with_state(|state, mtm| {
                    if state.open {
                        state.sync_login();
                        state.redraw(mtm);
                        state.trigger(Trigger::MenuOpened);
                    }
                });
            });
        }

        #[unsafe(method(menuDidClose:))]
        fn menu_did_close(&self, _: &NSMenu) {
            with_state(|state, mtm| {
                state.open = false;
                state.content.clear_hover();
                // Stop any spinner while the menu is closed.
                state.content.stop_spinners(mtm);
            });
        }
    }

    impl MenuDelegate {
        #[unsafe(method(refreshQuota:))]
        fn refresh_quota(&self, _: &NSMenuItem) {
            with_state(|state, _| state.trigger(Trigger::Manual));
        }

        #[unsafe(method(toggleLogin:))]
        fn toggle_login(&self, _: &NSMenuItem) {
            with_state(|state, _| state.toggle_login());
        }

        #[unsafe(method(quitQuota:))]
        fn quit_quota(&self, _: &NSMenuItem) {
            // A probe may own a live child process group. Let it finish its
            // cleanup before terminating the process.
            with_state(|state, _| state.quitting = true);
            finish_quit();
        }
    }
);

struct State {
    menu: Retained<NSMenu>,
    button: Retained<NSStatusBarButton>,
    refresh_item: Retained<NSMenuItem>,
    login_item: Retained<NSMenuItem>,
    login: Retained<SMAppService>,
    login_error: Option<Retained<NSString>>,
    content: MenuContent,
    requests: Sender<Trigger>,
    events: Receiver<Event>,
    rows: Vec<Row>,
    slots: Vec<Slot>,
    finished: Option<SystemTime>,
    probing: Option<Vendor>,
    running: bool,
    open: bool,
    quitting: bool,
    wake_timer: Option<Retained<NSTimer>>,
}

impl State {
    fn trigger(&mut self, trigger: Trigger) {
        if !self.quitting
            && refresh::should_refresh(
                trigger_for_check(&trigger),
                self.running,
                self.finished,
                SystemTime::now(),
            )
            && self.requests.send(trigger).is_ok()
        {
            self.running = true;
            self.update_refresh_item();
        }
    }

    fn update_refresh_item(&self) {
        let title = menu::refresh_title(self.running, self.finished);
        self.refresh_item.setTitle(&title.string());
        self.refresh_item.setAttributedTitle(Some(&title));
    }

    fn redraw(&mut self, mtm: MainThreadMarker) {
        let now = SystemTime::now();
        let slots = icon::slots(&self.rows, now);
        if slots != self.slots {
            self.button.setImage(Some(&icon::image(&slots)));
            self.slots = slots;
        }
        let label = NSString::from_str(&model::accessibility_label(&self.rows, now));
        self.button.setAccessibilityLabel(Some(&label));
        self.update_menu(mtm, now);
    }

    fn update_menu(&mut self, mtm: MainThreadMarker, now: SystemTime) {
        let spinner = if self.open { self.probing } else { None };
        self.content
            .update(mtm, &self.menu, &self.rows, now, spinner);
    }

    fn drain(&mut self, mtm: MainThreadMarker) {
        while let Ok(event) = self.events.try_recv() {
            refresh::apply(&mut self.rows, &event);
            match event {
                Event::Started(vendor) => {
                    self.probing = Some(vendor);
                    if self.open {
                        self.content
                            .update_vendor(mtm, &self.rows, vendor, SystemTime::now());
                    }
                    continue;
                }
                Event::Finished(..) => self.probing = None,
                Event::Done(time) => {
                    self.probing = None;
                    self.running = false;
                    self.finished = Some(time);
                    self.update_refresh_item();
                    continue;
                }
                Event::Detected(_) => {}
            }
            self.redraw(mtm);
        }
    }

    fn sync_login(&self) {
        let status = unsafe { self.login.status() };
        self.login_item.setState(if login_registered(status) {
            NSControlStateValueOn
        } else {
            NSControlStateValueOff
        });
        let awaiting_approval = (status == SMAppServiceStatus::RequiresApproval).then(|| {
            NSString::from_str("Approve AI Quota in System Settings → General → Login Items.")
        });
        self.login_item
            .setToolTip(self.login_error.as_deref().or(awaiting_approval.as_deref()));
    }

    fn toggle_login(&mut self) {
        let result = unsafe {
            if login_registered(self.login.status()) {
                self.login.unregisterAndReturnError()
            } else {
                self.login.registerAndReturnError()
            }
        };
        self.login_error = result.err().map(|error| error.localizedDescription());
        self.sync_login();
    }
}

fn login_registered(status: SMAppServiceStatus) -> bool {
    matches!(
        status,
        SMAppServiceStatus::Enabled | SMAppServiceStatus::RequiresApproval
    )
}

fn trigger_for_check(trigger: &Trigger) -> Trigger {
    match trigger {
        Trigger::Launch => Trigger::Launch,
        Trigger::Timer => Trigger::Timer,
        Trigger::MenuOpened => Trigger::MenuOpened,
        Trigger::Manual => Trigger::Manual,
        Trigger::Wake => Trigger::Wake,
    }
}

fn finish_quit() {
    let should_quit = APP.with_borrow(|state| {
        state
            .as_ref()
            .is_some_and(|state| state.quitting && !state.running)
    });
    if should_quit {
        if let Some(mtm) = MainThreadMarker::new() {
            NSApplication::sharedApplication(mtm).terminate(None);
        }
    }
}

fn deliver_events() {
    with_state(State::drain);
    finish_quit();
}

fn worker(home: PathBuf, requests: Receiver<Trigger>, events: Sender<Event>) {
    let mut refresher = Refresher::new(home);
    for trigger in requests {
        autoreleasepool(|_| {
            refresher.run_once(trigger, &mut |event| {
                if events.send(event).is_ok() {
                    on_main(deliver_events);
                }
            });
        });
    }
}

fn common_timer(
    interval: f64,
    repeats: bool,
    action: impl Fn(NonNull<NSTimer>) + Send + 'static,
) -> Retained<NSTimer> {
    let block = RcBlock::new(action);
    unsafe {
        let timer = NSTimer::timerWithTimeInterval_repeats_block(interval, repeats, &block);
        if repeats {
            timer.setTolerance(interval * 0.1);
        }
        NSRunLoop::currentRunLoop().addTimer_forMode(&timer, NSRunLoopCommonModes);
        timer
    }
}

fn schedule_wake() {
    with_state(|state, _| {
        if let Some(timer) = state.wake_timer.take() {
            timer.invalidate();
        }
        state.wake_timer = Some(common_timer(10.0, false, |_| {
            with_state(|state, _| {
                state.wake_timer = None;
                state.trigger(Trigger::Wake);
            });
        }));
    });
}

fn action(
    mtm: MainThreadMarker,
    target: &MenuDelegate,
    title: &str,
    key: &str,
    selector: Sel,
) -> Retained<NSMenuItem> {
    let item = unsafe {
        let item = NSMenuItem::initWithTitle_action_keyEquivalent(
            NSMenuItem::alloc(mtm),
            &NSString::from_str(title),
            Some(selector),
            &NSString::from_str(key),
        );
        item.setTarget(Some(target));
        item
    };
    if !key.is_empty() {
        item.setKeyEquivalentModifierMask(NSEventModifierFlags::Command);
    }
    item
}

pub fn home() -> Option<PathBuf> {
    std::env::var_os("HOME")
        .filter(|path| !path.is_empty())
        .map(PathBuf::from)
}

fn instance_lock(home: &Path) -> io::Result<Option<File>> {
    let directory = home.join("Library/Application Support/AI Quota");
    fs::create_dir_all(&directory)?;
    let file = OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(false)
        .open(directory.join("instance.lock"))?;
    match file.try_lock() {
        Ok(()) => Ok(Some(file)),
        Err(TryLockError::WouldBlock) => Ok(None),
        Err(TryLockError::Error(error)) => Err(error),
    }
}

pub fn run() {
    let Some(home) = home() else {
        eprintln!("AI Quota requires HOME");
        return;
    };
    let _instance = match instance_lock(&home) {
        Ok(Some(lock)) => lock,
        Ok(None) => return,
        Err(error) => {
            eprintln!("AI Quota could not acquire its instance lock: {error}");
            return;
        }
    };

    let mtm = MainThreadMarker::new().expect("AppKit requires the main thread");
    let app = NSApplication::sharedApplication(mtm);
    let menu = NSMenu::initWithTitle(NSMenu::alloc(mtm), &NSString::from_str("AI Quota"));
    let status = NSStatusBar::systemStatusBar().statusItemWithLength(NSVariableStatusItemLength);
    let button = status.button(mtm).expect("status item requires a button");
    let delegate: Retained<MenuDelegate> =
        unsafe { objc2::msg_send![MenuDelegate::alloc(mtm), init] };
    let refresh_item = action(mtm, &delegate, "Refresh", "r", sel!(refreshQuota:));
    let login_item = action(mtm, &delegate, "Open at login", "", sel!(toggleLogin:));
    let quit_item = action(mtm, &delegate, "Quit", "q", sel!(quitQuota:));
    app.setActivationPolicy(NSApplicationActivationPolicy::Accessory);
    menu.setMinimumWidth(336.0);
    menu.setAutoenablesItems(false);
    menu.setDelegate(Some(ProtocolObject::from_ref(&*delegate)));
    menu.addItem(&refresh_item);
    menu.addItem(&login_item);
    menu.addItem(&quit_item);

    let (requests, request_rx) = mpsc::channel();
    let (event_tx, events) = mpsc::channel();
    std::thread::spawn(move || worker(home, request_rx, event_tx));
    APP.with_borrow_mut(|state| {
        *state = Some(State {
            menu: menu.clone(),
            button,
            refresh_item,
            login_item,
            login: unsafe { SMAppService::mainAppService() },
            login_error: None,
            content: MenuContent::new(),
            requests,
            events,
            rows: Vec::new(),
            slots: Vec::new(),
            finished: None,
            probing: None,
            running: false,
            open: false,
            quitting: false,
            wake_timer: None,
        });
    });
    status.setMenu(Some(&menu));

    // Explicitly include menu tracking in the common modes used by timers and
    // deliveries. NSString and CFString are toll-free bridged.
    unsafe {
        let tracking = (NSEventTrackingRunLoopMode as *const NSString).cast();
        CFRunLoopAddCommonMode(CFRunLoopGetMain(), tracking);
    }
    let timer = common_timer(900.0, true, |_| {
        with_state(|state, mtm| {
            state.redraw(mtm);
            state.trigger(Trigger::Timer);
        });
    });
    let notifications = NSWorkspace::sharedWorkspace().notificationCenter();
    let woke = RcBlock::new(|_: NonNull<NSNotification>| on_main(schedule_wake));
    let observer = unsafe {
        notifications.addObserverForName_object_queue_usingBlock(
            Some(NSWorkspaceDidWakeNotification),
            None,
            None,
            &woke,
        )
    };

    with_state(|state, mtm| {
        state.redraw(mtm);
        state.trigger(Trigger::Launch);
    });
    app.run();

    timer.invalidate();
    unsafe { notifications.removeObserver((*observer).as_ref()) };
    status.setMenu(None);
    APP.with_borrow_mut(|state| {
        if let Some(state) = state.take() {
            if let Some(timer) = state.wake_timer {
                timer.invalidate();
            }
        }
    });
}
