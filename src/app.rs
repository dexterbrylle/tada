use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::ffi::c_void;
use std::fs::{self, File, OpenOptions, TryLockError};
use std::io;
use std::os::fd::AsRawFd;
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::ptr::NonNull;
use std::sync::atomic::{AtomicI32, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::Arc;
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
use crate::launch;
use crate::menu::{self, MenuContent, Part};
use crate::model::{self, Activity, Row, Vendor};
use crate::notify::{BannerHost, QuotaNotifier};
use crate::probe::{self, Cancellation};
use crate::refresh::{self, Event, Refresher, Trigger};

type StateAction = Box<dyn FnOnce(&mut State, MainThreadMarker)>;

thread_local! {
    static DEFERRED: Cell<bool> = const { Cell::new(false) };
    static PENDING: RefCell<VecDeque<StateAction>> = const { RefCell::new(VecDeque::new()) };
    static APP: RefCell<Option<State>> = const { RefCell::new(None) };
}

#[link(name = "CoreFoundation", kind = "framework")]
extern "C" {
    fn CFRunLoopGetMain() -> *mut c_void;
    fn CFRunLoopAddCommonMode(run_loop: *mut c_void, mode: *const c_void);
    fn CFRunLoopPerformBlock(run_loop: *mut c_void, mode: *const c_void, block: *const c_void);
    fn CFRunLoopWakeUp(run_loop: *mut c_void);
    fn CFRunLoopAddSource(run_loop: *mut c_void, source: *mut c_void, mode: *const c_void);
    fn CFFileDescriptorCreate(
        allocator: *const c_void,
        fd: i32,
        close_on_invalidate: u8,
        callback: extern "C" fn(*mut c_void, usize, *mut c_void),
        context: *const c_void,
    ) -> *mut c_void;
    fn CFFileDescriptorCreateRunLoopSource(
        allocator: *const c_void,
        descriptor: *mut c_void,
        order: isize,
    ) -> *mut c_void;
    fn CFFileDescriptorEnableCallBacks(descriptor: *mut c_void, flags: usize);
    fn CFFileDescriptorInvalidate(descriptor: *mut c_void);
    fn CFRelease(object: *const c_void);
    static kCFRunLoopCommonModes: *const c_void;
}

fn on_main(action: impl Fn() + Send + 'static) {
    let block = RcBlock::new(move || autoreleasepool(|_| action()));
    // Core Foundation copies the block and delivers it on the main run loop.
    unsafe {
        let main = CFRunLoopGetMain();
        CFRunLoopPerformBlock(main, kCFRunLoopCommonModes, RcBlock::as_ptr(&block).cast());
        CFRunLoopWakeUp(main);
    }
}

fn with_state(action: impl FnOnce(&mut State, MainThreadMarker) + 'static) {
    PENDING.with_borrow_mut(|pending| pending.push_back(Box::new(action)));
    if !DEFERRED.get() {
        drain_actions();
    }
}

pub(crate) fn disclose(part: Part) {
    // Both mouse and VoiceOver callbacks can arrive inside AppKit tracking.
    on_main(move || {
        with_state(move |state, mtm| {
            if state.open {
                state.content.disclose(part);
                state.update_menu(mtm, SystemTime::now());
            }
        });
    });
}

/// Closes the menu and opens `vendor`'s command line tool in a terminal.
pub(crate) fn launch(vendor: Vendor) {
    on_main(move || {
        with_state(move |state, _| {
            state.menu.cancelTracking();
            state.open_terminal(vendor);
        });
    });
}

fn drain_actions() {
    let Some(mtm) = MainThreadMarker::new() else {
        return;
    };
    APP.with(|cell| {
        let Ok(mut state) = cell.try_borrow_mut() else {
            return;
        };
        // Only process the actions already queued. Reentrant callbacks append
        // to the queue and run after AppKit returns to the main run loop.
        let count = PENDING.with_borrow(VecDeque::len);
        for _ in 0..count {
            let action = PENDING.with_borrow_mut(|pending| pending.pop_front().unwrap());
            if let Some(state) = state.as_mut() {
                autoreleasepool(|_| action(state, mtm));
            }
        }
        if PENDING.with_borrow(|pending| !pending.is_empty()) {
            DEFERRED.set(true);
            on_main(|| {
                DEFERRED.set(false);
                drain_actions();
            });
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
            with_state(|state, mtm| state.update_menu(mtm, SystemTime::now()));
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
                state.update_menu(mtm, SystemTime::now());
                state.content.clear_hover();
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

        #[unsafe(method(openTerminal:))]
        fn open_terminal(&self, item: &NSMenuItem) {
            if let Some(vendor) = usize::try_from(item.tag())
                .ok()
                .and_then(|index| Vendor::ALL.get(index).copied())
            {
                with_state(move |state, _| state.open_terminal(vendor));
            }
        }

        #[unsafe(method(quitQuota:))]
        fn quit_quota(&self, _: &NSMenuItem) {
            probe::request_process_termination();
            with_state(State::quit);
        }
    }
);

#[derive(Default)]
enum RefreshState {
    #[default]
    Idle,
    Running(Trigger),
    ManualPending,
    Quitting,
}

impl RefreshState {
    fn running(&self) -> bool {
        matches!(self, Self::Running(_) | Self::ManualPending)
    }

    fn request(&mut self, trigger: Trigger, finished: Option<SystemTime>, now: SystemTime) -> bool {
        match self {
            Self::Idle
                if refresh::should_refresh(trigger_for_check(&trigger), false, finished, now) =>
            {
                *self = Self::Running(trigger);
                true
            }
            Self::Running(Trigger::MenuOpened | Trigger::Timer | Trigger::Wake)
                if matches!(trigger, Trigger::Manual) =>
            {
                *self = Self::ManualPending;
                false
            }
            _ => false,
        }
    }

    fn done(&mut self) -> Option<Trigger> {
        let pending = matches!(self, Self::ManualPending);
        if self.running() {
            *self = Self::Idle;
        }
        pending.then_some(Trigger::Manual)
    }

    fn quit(&mut self) -> bool {
        if matches!(self, Self::Quitting) {
            return false;
        }
        *self = Self::Quitting;
        true
    }
}

struct State {
    cancellation: Arc<Cancellation>,
    menu: Retained<NSMenu>,
    button: Retained<NSStatusBarButton>,
    refresh_item: Retained<NSMenuItem>,
    terminal_item: Retained<NSMenuItem>,
    delegate: Retained<MenuDelegate>,
    home: PathBuf,
    programs: Vec<(Vendor, PathBuf)>,
    login_item: Retained<NSMenuItem>,
    login: Retained<SMAppService>,
    login_error: Option<Retained<NSString>>,
    content: MenuContent,
    requests: Sender<Trigger>,
    events: Receiver<Event>,
    rows: Vec<Row>,
    activity: Vec<(Vendor, Activity, SystemTime)>,
    slots: Vec<Slot>,
    accessibility_label: String,
    finished: Option<SystemTime>,
    refresh: RefreshState,
    probing: Option<Vendor>,
    spinner_timer: Option<Retained<NSTimer>>,
    open: bool,
    wake_timer: Option<Retained<NSTimer>>,
    notifier: QuotaNotifier,
    banners: BannerHost,
}

impl State {
    fn quit(&mut self, mtm: MainThreadMarker) {
        if !self.refresh.quit() {
            return;
        }
        self.cancellation.request();
        self.banners.dismiss_all();
        self.open = false;
        self.sync_spinner();
        self.menu.cancelTrackingWithoutAnimation();
        self.cancellation.cancel();
        // Let process exit remove the item. setVisible persists the hidden state across launches.
        NSApplication::sharedApplication(mtm).terminate(None);
    }

    fn open_terminal(&self, vendor: Vendor) {
        let Some((_, program)) = self.programs.iter().find(|(found, _)| *found == vendor) else {
            return;
        };
        if let Err(error) = launch::open(&self.home, vendor, program) {
            eprintln!(
                "Tada could not open {} in a terminal: {error}",
                vendor.name()
            );
        }
    }

    /// One item per command line tool, under "Open in Terminal" above Refresh.
    fn rebuild_terminal_menu(&self, mtm: MainThreadMarker) {
        let Some(submenu) = self.terminal_item.submenu() else {
            return;
        };
        submenu.removeAllItems();
        for (vendor, _) in &self.programs {
            if !launch::launches(*vendor) {
                continue;
            }
            let item = action(mtm, &self.delegate, vendor.name(), "", sel!(openTerminal:));
            let index = Vendor::ALL
                .iter()
                .position(|known| known == vendor)
                .unwrap();
            item.setTag(index as isize);
            submenu.addItem(&item);
        }
        self.terminal_item.setHidden(submenu.numberOfItems() == 0);
    }

    fn trigger(&mut self, trigger: Trigger) {
        if self.start_refresh(trigger) {
            self.update_refresh_item();
        }
    }

    fn start_refresh(&mut self, trigger: Trigger) -> bool {
        if self.cancellation.requested()
            || !self.refresh.request(
                trigger_for_check(&trigger),
                self.finished,
                SystemTime::now(),
            )
        {
            return false;
        }
        if self.requests.send(trigger).is_err() {
            self.refresh = RefreshState::Idle;
            return false;
        }
        true
    }

    fn update_refresh_item(&self) {
        let title = menu::refresh_title(self.refresh.running(), self.finished);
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
        let label = model::accessibility_label(&self.rows, now);
        if label != self.accessibility_label {
            self.button
                .setAccessibilityLabel(Some(&NSString::from_str(&label)));
            self.accessibility_label = label;
        }
        // menuNeedsUpdate refreshes the contents before the menu opens.
        if self.open {
            self.update_menu(mtm, now);
        }
    }

    fn update_menu(&mut self, mtm: MainThreadMarker, now: SystemTime) {
        let spinner = if self.open { self.probing } else { None };
        self.content
            .update(mtm, &self.menu, &self.rows, &self.activity, now, spinner);
        self.sync_spinner();
    }

    fn sync_spinner(&mut self) {
        if self.open
            && self
                .probing
                .is_some_and(|vendor| self.content.shows_detail(vendor))
        {
            if self.spinner_timer.is_none() {
                self.spinner_timer = Some(common_timer(0.09, true, |_| {
                    with_state(|state, _| {
                        if let Some(vendor) = state.probing.filter(|_| state.open) {
                            state.content.advance_spinner(vendor);
                        }
                    });
                }));
            }
        } else if let Some(timer) = self.spinner_timer.take() {
            timer.invalidate();
        }
    }

    fn drain(&mut self, mtm: MainThreadMarker) {
        // A probe finishing and the next one starting often arrive together.
        // Apply the whole batch before rebuilding the open menu.
        let mut redraw = false;
        while let Ok(event) = self.events.try_recv() {
            refresh::apply(&mut self.rows, &event);
            if let Event::Finished(vendor, Ok(reading)) = &event {
                let now = menu::unix_seconds(SystemTime::now());
                for alert in self.notifier.observe(*vendor, reading, now) {
                    self.banners.enqueue(alert);
                }
            }
            match event {
                Event::Started(vendor) => {
                    self.probing = Some(vendor);
                    redraw |= self.open;
                    continue;
                }
                Event::Done(time) => {
                    self.finished = Some(time);
                    if let Some(trigger) = self.refresh.done() {
                        self.start_refresh(trigger);
                    }
                    self.update_refresh_item();
                    continue;
                }
                Event::Finished(..) => {
                    self.probing = None;
                }
                Event::Activity(vendor, counts) => {
                    self.activity.retain(|(held, _, _)| *held != vendor);
                    self.activity.push((vendor, counts, SystemTime::now()));
                }
                Event::Programs(programs) => {
                    self.programs = programs;
                    self.rebuild_terminal_menu(mtm);
                    continue;
                }
                Event::Detected(_) => {}
            }
            redraw = true;
        }
        if redraw {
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
            NSString::from_str("Approve Tada in System Settings → General → Login Items.")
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

fn worker(
    home: PathBuf,
    requests: Receiver<Trigger>,
    events: Sender<Event>,
    cancellation: Arc<Cancellation>,
) {
    cancellation.install();
    let mut refresher = Refresher::new(home);
    for trigger in requests {
        if cancellation.requested() {
            break;
        }
        autoreleasepool(|_| {
            refresher.run_once(trigger, &mut |event| {
                if !cancellation.requested() && events.send(event).is_ok() {
                    on_main(|| with_state(State::drain));
                }
            });
        });
    }
}

const SIGTERM: i32 = 15;
static SIGNAL_WRITER: AtomicI32 = AtomicI32::new(-1);

extern "C" {
    fn signal(number: i32, handler: usize) -> usize;
    fn write(fd: i32, data: *const c_void, len: usize) -> isize;
    fn __error() -> *mut i32;
}

extern "C" fn signal_quit(_: i32) {
    probe::request_process_termination();
    let fd = SIGNAL_WRITER.load(Ordering::Relaxed);
    if fd >= 0 {
        // The nonblocking socket wakes the listener. A full socket already
        // has a quit notification pending. Preserve the interrupted errno.
        unsafe {
            let errno = __error();
            let saved = *errno;
            write(fd, [1u8].as_ptr().cast(), 1);
            *errno = saved;
        }
    }
}

extern "C" fn deliver_quit_signal(_: *mut c_void, _: usize, _: *mut c_void) {
    // CFFileDescriptor disables this callback after delivery. The unread
    // byte stays in the socket, and further signals need no new action.
    with_state(State::quit);
}

struct QuitSignal {
    previous: Option<usize>,
    descriptor: NonNull<c_void>,
    _reader: UnixStream,
    writer: UnixStream,
}

impl QuitSignal {
    fn install() -> io::Result<Self> {
        const READ_CALLBACK: usize = 1;
        let (reader, writer) = UnixStream::pair()?;
        writer.set_nonblocking(true)?;
        // CF observes the reader. The socket ends remain owned by QuitSignal.
        let descriptor = NonNull::new(unsafe {
            CFFileDescriptorCreate(
                std::ptr::null(),
                reader.as_raw_fd(),
                0,
                deliver_quit_signal,
                std::ptr::null(),
            )
        })
        .ok_or_else(|| io::Error::other("could not observe signal socket"))?;
        let mut registration = Self {
            previous: None,
            descriptor,
            _reader: reader,
            writer,
        };
        unsafe {
            let source =
                CFFileDescriptorCreateRunLoopSource(std::ptr::null(), descriptor.as_ptr(), 0);
            if source.is_null() {
                return Err(io::Error::other("could not create signal run loop source"));
            }
            CFRunLoopAddSource(CFRunLoopGetMain(), source, kCFRunLoopCommonModes);
            CFRelease(source);
            CFFileDescriptorEnableCallBacks(descriptor.as_ptr(), READ_CALLBACK);
        }
        SIGNAL_WRITER.store(registration.writer.as_raw_fd(), Ordering::Relaxed);
        let previous = unsafe { signal(SIGTERM, signal_quit as *const () as usize) };
        if previous == usize::MAX {
            return Err(io::Error::last_os_error());
        }
        registration.previous = Some(previous);
        Ok(registration)
    }
}

impl Drop for QuitSignal {
    fn drop(&mut self) {
        SIGNAL_WRITER.store(-1, Ordering::Relaxed);
        unsafe {
            if let Some(previous) = self.previous {
                signal(SIGTERM, previous);
            }
            CFFileDescriptorInvalidate(self.descriptor.as_ptr());
            CFRelease(self.descriptor.as_ptr());
        }
    }
}

pub(crate) fn common_timer(
    interval: f64,
    repeats: bool,
    action: impl Fn(NonNull<NSTimer>) + 'static,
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
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
}

fn instance_lock(home: &Path) -> io::Result<Option<File>> {
    let directory = home.join("Library/Application Support/Tada");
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
        eprintln!("Tada requires HOME");
        return;
    };
    let _instance = match instance_lock(&home) {
        Ok(Some(lock)) => lock,
        Ok(None) => return,
        Err(error) => {
            eprintln!("Tada could not acquire its instance lock: {error}");
            return;
        }
    };

    let mtm = MainThreadMarker::new().expect("AppKit requires the main thread");
    let app = NSApplication::sharedApplication(mtm);
    let menu = NSMenu::initWithTitle(NSMenu::alloc(mtm), &NSString::from_str("Tada"));
    let status = NSStatusBar::systemStatusBar().statusItemWithLength(NSVariableStatusItemLength);
    let button = status.button(mtm).expect("status item requires a button");
    let delegate: Retained<MenuDelegate> =
        unsafe { objc2::msg_send![MenuDelegate::alloc(mtm), init] };
    let terminal_menu =
        NSMenu::initWithTitle(NSMenu::alloc(mtm), &NSString::from_str("Open in Terminal"));
    terminal_menu.setAutoenablesItems(false);
    let terminal_item = NSMenuItem::new(mtm);
    terminal_item.setTitle(&NSString::from_str("Open in Terminal"));
    terminal_item.setSubmenu(Some(&terminal_menu));
    terminal_item.setHidden(true);
    let refresh_item = action(mtm, &delegate, "Refresh", "r", sel!(refreshQuota:));
    let login_item = action(mtm, &delegate, "Open at login", "", sel!(toggleLogin:));
    let quit_item = action(mtm, &delegate, "Quit", "q", sel!(quitQuota:));
    app.setActivationPolicy(NSApplicationActivationPolicy::Accessory);
    menu.setMinimumWidth(336.0);
    menu.setAutoenablesItems(false);
    menu.setDelegate(Some(ProtocolObject::from_ref(&*delegate)));
    menu.addItem(&terminal_item);
    menu.addItem(&refresh_item);
    menu.addItem(&login_item);
    menu.addItem(&quit_item);

    let (requests, request_rx) = mpsc::channel();
    let (event_tx, events) = mpsc::channel();
    let cancellation = Arc::new(Cancellation::default());
    let _quit_signal = match QuitSignal::install() {
        Ok(signal) => signal,
        Err(error) => {
            eprintln!("Tada could not handle SIGTERM: {error}");
            return;
        }
    };
    let worker_cancellation = cancellation.clone();
    let worker_home = home.clone();
    std::thread::spawn(move || worker(worker_home, request_rx, event_tx, worker_cancellation));
    APP.with_borrow_mut(|state| {
        *state = Some(State {
            cancellation,
            menu: menu.clone(),
            button,
            refresh_item,
            terminal_item,
            delegate: delegate.clone(),
            home,
            programs: Vec::new(),
            login_item,
            login: unsafe { SMAppService::mainAppService() },
            login_error: None,
            content: MenuContent::new(),
            requests,
            events,
            rows: Vec::new(),
            activity: Vec::new(),
            slots: Vec::new(),
            accessibility_label: String::new(),
            finished: None,
            refresh: RefreshState::default(),
            probing: None,
            spinner_timer: None,
            open: false,
            wake_timer: None,
            notifier: QuotaNotifier::default(),
            banners: BannerHost::new(mtm),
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
    if let Some(mut state) = APP.with_borrow_mut(Option::take) {
        state.cancellation.cancel();
        state.open = false;
        state.sync_spinner();
        if let Some(timer) = state.wake_timer {
            timer.invalidate();
        }
        state.banners.dismiss_all();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: SystemTime = SystemTime::UNIX_EPOCH;

    #[test]
    fn manual_requests_coalesce_behind_an_automatic_refresh() {
        for automatic in [Trigger::MenuOpened, Trigger::Timer, Trigger::Wake] {
            let mut refresh = RefreshState::default();
            assert!(refresh.request(automatic, None, NOW));
            assert!(!refresh.request(Trigger::Manual, None, NOW));
            assert!(!refresh.request(Trigger::Manual, None, NOW));
            assert!(refresh.running());

            let Some(next @ Trigger::Manual) = refresh.done() else {
                panic!("expected a manual follow-up");
            };
            assert!(refresh.request(next, Some(NOW), NOW));
            assert!(refresh.running());
            assert!(refresh.done().is_none());
            assert!(!refresh.running());
        }
    }

    #[test]
    fn launch_and_manual_refreshes_absorb_manual_requests() {
        for trigger in [Trigger::Launch, Trigger::Manual] {
            let mut refresh = RefreshState::default();
            assert!(refresh.request(trigger, None, NOW));
            assert!(!refresh.request(Trigger::Manual, None, NOW));
            assert!(refresh.done().is_none());
        }
    }

    #[test]
    fn automatic_requests_do_not_queue_or_bypass_freshness() {
        let mut refresh = RefreshState::default();
        assert!(!refresh.request(Trigger::MenuOpened, Some(NOW), NOW));
        assert!(refresh.request(Trigger::MenuOpened, None, NOW));
        assert!(!refresh.request(Trigger::Timer, None, NOW));
        assert!(refresh.done().is_none());
    }

    #[test]
    fn quit_discards_pending_manual_and_blocks_new_refreshes() {
        let mut refresh = RefreshState::default();
        assert!(refresh.request(Trigger::MenuOpened, None, NOW));
        assert!(!refresh.request(Trigger::Manual, None, NOW));
        assert!(refresh.quit());
        assert!(refresh.done().is_none());
        assert!(!refresh.request(Trigger::Manual, None, NOW));
        assert!(!refresh.request(Trigger::Timer, None, NOW));
    }
}
