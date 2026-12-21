//! The menu bar owns the main run loop. Settings is a separate, on-demand app.

use dispatch2::DispatchQueue;
use insen_core::{Core, CoreStatus, bluetooth};
use objc2::{
    AnyThread, DefinedClass, MainThreadOnly, define_class, msg_send,
    rc::Retained,
    runtime::{AnyObject, ProtocolObject},
    sel,
};
use objc2_app_kit::{
    NSApplication, NSApplicationActivationPolicy, NSApplicationDelegate, NSEventMask,
    NSEventModifierFlags, NSEventType, NSImage, NSMenu, NSMenuItem, NSRunningApplication,
    NSSquareStatusItemLength, NSStatusBar, NSStatusBarButton, NSStatusItem, NSWorkspace,
    NSWorkspaceDidWakeNotification, NSWorkspaceOpenConfiguration, NSWorkspaceWillSleepNotification,
};
use objc2_foundation::{
    MainThreadMarker, NSArray, NSBundle, NSData, NSNotification, NSObject, NSObjectProtocol,
    NSPoint, NSSize, NSString, NSURL, ns_string,
};
use std::{
    cell::{Cell, OnceCell},
    sync::mpsc::Sender,
};

struct State {
    core: Core,
    events: Cell<Option<Sender<bluetooth::Event>>>,
    controller: OnceCell<bluetooth::Controller>,
    item: Retained<NSStatusItem>,
    menu: Retained<NSMenu>,
    label: Retained<NSMenuItem>,
    settings: OnceCell<Retained<NSMenuItem>>,
}

pub fn run(core: Core, events: Sender<bluetooth::Event>) {
    let mtm = MainThreadMarker::new().expect("AppKit requires the main thread");
    let app = NSApplication::sharedApplication(mtm);
    app.setActivationPolicy(NSApplicationActivationPolicy::Accessory);
    let item = NSStatusBar::systemStatusBar().statusItemWithLength(NSSquareStatusItemLength);
    let menu = NSMenu::new(mtm);
    menu.setAutoenablesItems(false);
    let label = NSMenuItem::new(mtm);
    label.setEnabled(false);
    menu.addItem(&label);
    let delegate = InsenDelegate::alloc(mtm).set_ivars(State {
        core,
        events: Cell::new(Some(events)),
        controller: OnceCell::new(),
        item,
        menu,
        label,
        settings: OnceCell::new(),
    });
    // SAFETY: InsenDelegate inherits NSObject's initializer.
    let delegate: Retained<InsenDelegate> = unsafe { msg_send![super(delegate), init] };
    app.setDelegate(Some(ProtocolObject::from_ref(&*delegate)));
    app.run();
}

fn on_main(action: impl FnOnce(&InsenDelegate) + Send + 'static) {
    DispatchQueue::main().exec_async(move || {
        let mtm = MainThreadMarker::new().expect("main queue");
        if let Some(delegate) = NSApplication::sharedApplication(mtm).delegate() {
            let object: &AnyObject = (*delegate).as_ref();
            if let Some(shell) = object.downcast_ref::<InsenDelegate>() {
                action(shell);
            }
        }
    });
}

pub fn select_device(id: Option<String>) {
    on_main(move |shell| {
        if let Some(controller) = shell.ivars().controller.get() {
            match id {
                Some(id) => controller.select_device(id),
                None => controller.refresh_devices(),
            }
        }
    });
}

pub fn sync_settings() {
    on_main(|shell| {
        if let Some(controller) = shell.ivars().controller.get() {
            controller.sync_settings();
        }
    });
}

pub fn refresh() {
    on_main(InsenDelegate::update);
}

fn settings_url() -> Option<Retained<NSURL>> {
    NSBundle::mainBundle()
        .bundleURL()
        .URLByAppendingPathComponent_isDirectory(
            ns_string!("Contents/Helpers/InsenSettings.app"),
            true,
        )
}

fn close_settings() {
    let Some(path) = settings_url()
        .and_then(|url| url.to_file_path())
        .and_then(|path| path.canonicalize().ok())
    else {
        return;
    };
    let apps = NSRunningApplication::runningApplicationsWithBundleIdentifier(ns_string!(
        "io.insen.settings"
    ));
    for app in apps.iter() {
        let candidate = app
            .bundleURL()
            .and_then(|url| url.to_file_path())
            .and_then(|bundle| bundle.canonicalize().ok());
        if candidate.as_ref() == Some(&path) {
            app.terminate();
        }
    }
}

#[derive(Debug, PartialEq, Eq, Copy, Clone)]
enum Icon {
    Offline,
    Ready,
    Live,
}

impl Icon {
    const fn svg(self) -> &'static [u8] {
        match self {
            Self::Offline => include_bytes!("../icons/offline.svg"),
            Self::Ready => include_bytes!("../icons/remote.svg"),
            Self::Live => include_bytes!("../icons/live.svg"),
        }
    }

    fn image(self, description: &NSString) -> Option<Retained<NSImage>> {
        let image = NSImage::initWithData(NSImage::alloc(), &NSData::with_bytes(self.svg()))
            .or_else(|| {
                NSImage::imageWithSystemSymbolName_accessibilityDescription(
                    if self == Self::Live {
                        ns_string!("mic.fill")
                    } else {
                        ns_string!("mic")
                    },
                    Some(description),
                )
            })?;
        image.setTemplate(true);
        image.setSize(NSSize::new(18.0, 18.0));
        image.setAccessibilityDescription(Some(description));
        Some(image)
    }
}

fn presentation(status: &CoreStatus) -> (Icon, String) {
    let message = match status.connection.as_str() {
        "ready" => {
            let (symbol, state) = if !status.mic_available {
                (Icon::Ready, "已连接 · 虚拟麦克风不可用")
            } else if status.streaming {
                (Icon::Live, "正在收音")
            } else {
                (Icon::Ready, "已连接")
            };
            let name = status.device_name.as_deref().unwrap_or("遥控器");
            return (symbol, format!("{name} · {state}"));
        }
        "powered_off" => "蓝牙已关闭",
        "denied" => "蓝牙未授权",
        "unsupported" => "设备不受支持",
        _ => "暂无可用遥控器",
    };
    (Icon::Offline, message.into())
}

impl InsenDelegate {
    fn open_settings(&self) {
        let Some(url) = settings_url() else { return };
        if let Some(controller) = self.ivars().controller.get() {
            controller.sync_settings();
        }
        let config = NSWorkspaceOpenConfiguration::configuration();
        config.setArguments(&NSArray::from_slice(&[ns_string!("--settings")]));
        config.setActivates(true);
        config.setAddsToRecentItems(false);
        config.setCreatesNewApplicationInstance(false);
        config.setAllowsRunningApplicationSubstitution(false);
        NSWorkspace::sharedWorkspace()
            .openApplicationAtURL_configuration_completionHandler(&url, &config, None);
    }

    fn install(&self) {
        let mtm = self.mtm();
        let state = self.ivars();
        let button = state.item.button(mtm).expect("NSStatusBarButton");
        let menu = &state.menu;
        let center = NSWorkspace::sharedWorkspace().notificationCenter();
        // SAFETY: Actions and notification selectors below take one object.
        // The app delegate outlives its buttons and observers on the main thread.
        unsafe {
            button.setTarget(Some(self));
            button.setAction(Some(sel!(insenClick:)));
            button.sendActionOn(NSEventMask::LeftMouseUp | NSEventMask::RightMouseUp);
            let add = |title: &NSString, action, key: &NSString| {
                menu.addItemWithTitle_action_keyEquivalent(title, Some(action), key)
                    .setTarget(Some(self));
            };
            menu.addItem(&NSMenuItem::separatorItem(mtm));
            state.settings.get_or_init(|| {
                let item = menu.addItemWithTitle_action_keyEquivalent(
                    ns_string!("设置…"),
                    Some(sel!(insenSettings:)),
                    ns_string!(","),
                );
                item.setTarget(Some(self));
                item
            });
            menu.addItem(&NSMenuItem::separatorItem(mtm));
            add(ns_string!("退出应声"), sel!(insenQuit:), ns_string!("q"));
            center.addObserver_selector_name_object(
                self,
                sel!(insenSleep:),
                Some(NSWorkspaceWillSleepNotification),
                None,
            );
            center.addObserver_selector_name_object(
                self,
                sel!(insenWake:),
                Some(NSWorkspaceDidWakeNotification),
                None,
            );
        }
        self.update();
    }

    fn update(&self) {
        let state = self.ivars();
        let status = state.core.status();
        let (symbol, label) = presentation(&status);
        if let Some(settings) = state.settings.get() {
            settings.setTitle(if status.mic_available {
                ns_string!("设置…")
            } else {
                ns_string!("设置麦克风…")
            });
        }
        let label = NSString::from_str(&label);
        if state.label.title() == label {
            return;
        }
        state.label.setTitle(&label);
        if let Some(button) = state.item.button(self.mtm()) {
            button.setAppearsDisabled(symbol == Icon::Offline);
            if let Some(image) = symbol.image(&label) {
                button.setImage(Some(&image));
            }
        }
    }
}

define_class!(
    // SAFETY: NSObject has no extra invariants. All AppKit and Bluetooth
    // objects are created and used on the main thread.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[ivars = State]
    struct InsenDelegate;

    unsafe impl NSObjectProtocol for InsenDelegate {}

    unsafe impl NSApplicationDelegate for InsenDelegate {
        #[unsafe(method(applicationDidFinishLaunching:))]
        fn launched(&self, _note: &NSNotification) {
            let state = self.ivars();
            if let Some(events) = state.events.take() {
                self.install();
                state.controller.get_or_init(|| bluetooth::start(events, state.core.clone()));
            }
        }

        #[unsafe(method(applicationShouldHandleReopen:hasVisibleWindows:))]
        fn reopen(&self, _app: &NSApplication, _visible: bool) -> bool {
            if self.ivars().controller.get().is_some() {
                self.open_settings();
            }
            false
        }

        #[unsafe(method(applicationWillTerminate:))]
        fn terminate(&self, _note: &NSNotification) {
            let center = NSWorkspace::sharedWorkspace().notificationCenter();
            // SAFETY: self is the observer installed in install().
            unsafe { center.removeObserver(self) };
            let state = self.ivars();
            if let Some(controller) = state.controller.get() {
                controller.stop();
            }
            state.core.shutdown();
            close_settings();
        }
    }

    impl InsenDelegate {
        #[unsafe(method(insenClick:))]
        fn click(&self, button: &NSStatusBarButton) {
            let event = NSApplication::sharedApplication(self.mtm()).currentEvent();
            if event.is_some_and(|e| e.r#type() == NSEventType::RightMouseUp
                || e.modifierFlags().contains(NSEventModifierFlags::Control)) {
                let y = if button.isFlipped() { button.bounds().size.height } else { 0.0 };
                self.ivars().menu.popUpMenuPositioningItem_atLocation_inView(
                    None, NSPoint::new(0.0, y), Some(button),
                );
            } else {
                self.open_settings();
            }
        }

        #[unsafe(method(insenSettings:))]
        fn settings(&self, _item: &NSMenuItem) {
            self.open_settings();
        }

        #[unsafe(method(insenQuit:))]
        fn quit(&self, _item: &NSMenuItem) {
            NSApplication::sharedApplication(self.mtm()).terminate(None);
        }

        #[unsafe(method(insenSleep:))]
        fn sleep(&self, _note: &NSNotification) {
            if let Some(controller) = self.ivars().controller.get() {
                controller.suspend();
            }
        }

        #[unsafe(method(insenWake:))]
        fn wake(&self, _note: &NSNotification) {
            if let Some(controller) = self.ivars().controller.get() {
                controller.resume();
            }
        }
    }
);

#[cfg(test)]
mod tests {
    use super::*;
    use objc2::ClassType;

    #[test]
    fn delegate_registers_without_launching_appkit() {
        let _ = InsenDelegate::class();
    }

    #[test]
    fn live_icon_requires_a_connected_remote_and_available_microphone() {
        let mut status = CoreStatus {
            connection: "ready".into(),
            mic_available: true,
            ..CoreStatus::default()
        };
        assert_eq!(presentation(&status).0, Icon::Ready);
        status.streaming = true;
        assert_eq!(presentation(&status).0, Icon::Live);
        status.mic_available = false;
        assert_eq!(
            presentation(&status),
            (Icon::Ready, "遥控器 · 已连接 · 虚拟麦克风不可用".to_owned())
        );
        status.mic_available = true;
        status.connection = "disconnected".into();
        assert_eq!(presentation(&status).0, Icon::Offline);
    }

    #[test]
    fn status_svgs_load_as_18pt_template_images() {
        let desc = ns_string!("应声");
        for icon in [Icon::Offline, Icon::Ready, Icon::Live] {
            let svg_image =
                NSImage::initWithData(NSImage::alloc(), &NSData::with_bytes(icon.svg()))
                    .expect("status svg should parse into NSImage");
            assert_eq!(svg_image.size(), NSSize::new(18.0, 18.0));
            let rendered = icon.image(desc).expect("template image");
            assert!(rendered.isTemplate());
            assert_eq!(rendered.size(), NSSize::new(18.0, 18.0));
        }
    }
}
