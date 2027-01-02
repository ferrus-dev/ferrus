//! Drives the real window without a display and saves what it draws.
#![allow(clippy::unwrap_used)]

use crate::{
    app::{self, Desktop},
    assets::Assets,
    theme,
};
use gpui::{
    AnyWindowHandle, AppContext, HeadlessAppContext, Keystroke, Modifiers, MouseButton,
    MouseDownEvent, MouseMoveEvent, MouseUpEvent, PlatformInput, ScrollDelta, ScrollEvent,
    WindowAppearance, point, px, size,
};
use gpui_component::Root;
use std::{sync::Arc, time::Duration};

/// Follows a script: `click X Y`, `move X Y`, `drag X Y X Y`, `scroll X Y DY`, `type TEXT`, `key KEYS`,
/// `menu X Y` for the other button, `do ACTION` for what is in the menus, `add FOLDER`, `offer VERSION`,
/// `wait SECONDS`, `dark`, `light`, `shot NAME`, `quit`.
#[test]
#[ignore = "needs a GPU and FERRUS_TOUR, a file with the script"]
fn tour() {
    let Some(script) = std::env::var_os("FERRUS_TOUR") else {
        return;
    };
    let shots = std::path::PathBuf::from(std::env::var_os("FERRUS_SHOTS").unwrap());
    let mut cx = HeadlessAppContext::with_platform(
        Arc::new(gpui_platform_apple::AppleTextSystem::new()),
        Arc::new(Assets),
        gpui_platform::current_headless_renderer,
    );
    cx.allow_parking();
    cx.update(app::prepare);
    // Questions are drawn in the window, where the script can answer them.
    cx.update(|cx| cx.set_prompt_builder(crate::question::ask));
    let mut desktop = None;
    let window = cx
        .open_window(size(px(1240.), px(820.)), |window, cx| {
            // As on a desktop, clicks reach a window that is the active one.
            window.activate_window();
            let view = desktop.insert(cx.new(|cx| Desktop::new(window, cx)));
            view.update(cx, |desktop, cx| desktop.reload(None, window, cx));
            cx.new(|cx| Root::new(view.clone(), window, cx))
        })
        .unwrap();
    let desktop = desktop.unwrap();
    let window: AnyWindowHandle = window.into();

    let (send, lines) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        use std::io::BufRead;
        let mut script = std::io::BufReader::new(std::fs::File::open(script).unwrap());
        loop {
            let mut line = String::new();
            // At the end of the file, wait for more steps.
            if script.read_line(&mut line).unwrap() == 0 {
                std::thread::sleep(Duration::from_millis(50));
            } else if send.send(line.trim_end_matches('\n').to_owned()).is_err() {
                return;
            }
        }
    });
    loop {
        settle(&mut cx, 0.05);
        let Ok(line) = lines.try_recv() else {
            continue;
        };
        let (verb, rest) = line.split_once(' ').unwrap_or((line.as_str(), ""));
        let numbers: Vec<f32> = rest.split(' ').filter_map(|n| n.parse().ok()).collect();
        let at = || point(px(numbers[0]), px(numbers[1]));
        match verb {
            "click" => {
                send_event(
                    &mut cx,
                    window,
                    PlatformInput::MouseMove(MouseMoveEvent {
                        position: at(),
                        ..Default::default()
                    }),
                );
                send_event(
                    &mut cx,
                    window,
                    PlatformInput::MouseDown(MouseDownEvent {
                        position: at(),
                        button: MouseButton::Left,
                        click_count: 1,
                        ..Default::default()
                    }),
                );
                send_event(
                    &mut cx,
                    window,
                    PlatformInput::MouseUp(MouseUpEvent {
                        position: at(),
                        button: MouseButton::Left,
                        click_count: 1,
                        ..Default::default()
                    }),
                );
            }
            "menu" => {
                let (position, button) = (at(), MouseButton::Right);
                let down = MouseDownEvent {
                    position,
                    button,
                    click_count: 1,
                    ..Default::default()
                };
                send_event(&mut cx, window, PlatformInput::MouseDown(down));
                let up = MouseUpEvent {
                    position,
                    button,
                    click_count: 1,
                    ..Default::default()
                };
                send_event(&mut cx, window, PlatformInput::MouseUp(up));
            }
            "do" => cx.update(|cx| {
                let action = cx.build_action(&format!("ferrus_desktop::{rest}"), None);
                cx.dispatch_action(&*action.unwrap());
            }),
            // On a link that the editor draws while the key is held.
            "follow" => {
                let modifiers = cx.update(|cx| Modifiers::secondary_key(cx));
                let position = at();
                let step = MouseMoveEvent {
                    position,
                    modifiers,
                    ..Default::default()
                };
                send_event(&mut cx, window, PlatformInput::MouseMove(step));
                settle(&mut cx, numbers[2]);
                let down = MouseDownEvent {
                    position,
                    modifiers,
                    button: MouseButton::Left,
                    click_count: 1,
                    ..Default::default()
                };
                send_event(&mut cx, window, PlatformInput::MouseDown(down));
                let up = MouseUpEvent {
                    position,
                    modifiers,
                    button: MouseButton::Left,
                    click_count: 1,
                };
                send_event(&mut cx, window, PlatformInput::MouseUp(up));
            }
            "drag" => {
                let end = point(px(numbers[2]), px(numbers[3]));
                let button = MouseButton::Left;
                let down = MouseDownEvent {
                    position: at(),
                    button,
                    click_count: 1,
                    ..Default::default()
                };
                send_event(&mut cx, window, PlatformInput::MouseDown(down));
                for position in [at() + (end - at()) / 2., end] {
                    let pressed_button = Some(button);
                    let step = MouseMoveEvent {
                        position,
                        pressed_button,
                        ..Default::default()
                    };
                    send_event(&mut cx, window, PlatformInput::MouseMove(step));
                }
                let up = MouseUpEvent {
                    position: end,
                    button,
                    click_count: 1,
                    ..Default::default()
                };
                send_event(&mut cx, window, PlatformInput::MouseUp(up));
            }
            "move" => send_event(
                &mut cx,
                window,
                PlatformInput::MouseMove(MouseMoveEvent {
                    position: at(),
                    ..Default::default()
                }),
            ),
            "scroll" => send_event(
                &mut cx,
                window,
                PlatformInput::Scroll(ScrollEvent {
                    position: at(),
                    delta: ScrollDelta::Pixels(point(px(0.), px(numbers[2]))),
                    ..Default::default()
                }),
            ),
            "type" => {
                for char in rest.chars() {
                    let key = Keystroke {
                        modifiers: Modifiers::default(),
                        key: char.to_string(),
                        key_char: Some(char.to_string()),
                    };
                    press(&mut cx, window, key);
                }
            }
            "key" => {
                let os = cx.update(|cx| cx.platform_info().os);
                for key in rest.split(' ') {
                    press(&mut cx, window, Keystroke::parse_with_os(key, os).unwrap());
                }
            }
            "add" => cx
                .update_window(window, |_, window, cx| {
                    desktop.update(cx, |desktop, cx| {
                        desktop.add(rest.into(), window, cx);
                    });
                })
                .unwrap(),
            "offer" => desktop.update(&mut cx, |desktop, cx| {
                let version = rest.into();
                desktop.offer(ferrus::bridge::Update { version }, cx);
            }),
            "wait" => settle(&mut cx, numbers[0]),
            "dark" => cx.update(|cx| theme::apply(WindowAppearance::Dark, cx)),
            "light" => cx.update(|cx| theme::apply(WindowAppearance::Light, cx)),
            "shot" => {
                settle(&mut cx, 0.4);
                cx.update_window(window, |_, window, cx| {
                    window.refresh();
                    window.draw(cx).clear(cx);
                })
                .unwrap();
                let image = cx.capture_screenshot(window).unwrap();
                image.save(shots.join(format!("{rest}.png"))).unwrap();
                println!("saved {rest}");
            }
            "quit" => return,
            "" => {}
            other => panic!("unknown step {other}"),
        }
    }
}

fn press(cx: &mut HeadlessAppContext, window: AnyWindowHandle, key: Keystroke) {
    cx.update_window(window, |_, window, cx| {
        window.dispatch_keystroke(key, cx);
    })
    .unwrap();
    cx.run_until_parked();
}

fn send_event(cx: &mut HeadlessAppContext, window: AnyWindowHandle, event: PlatformInput) {
    cx.update_window(window, |_, window, cx| {
        window.draw(cx).clear(cx);
        window.dispatch_event(event, cx);
    })
    .unwrap();
    cx.run_until_parked();
}

/// Let real processes answer while the simulated clock follows the real one.
fn settle(cx: &mut HeadlessAppContext, seconds: f32) {
    let step = Duration::from_millis(20);
    for _ in 0..(seconds / step.as_secs_f32()).ceil() as usize {
        std::thread::sleep(step);
        cx.advance_clock(step);
        cx.run_until_parked();
    }
}
