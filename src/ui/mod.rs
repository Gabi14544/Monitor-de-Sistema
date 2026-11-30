mod dashboard;
mod maintenance;
mod processes;

use crate::metrics::{self, Sample};
use gtk::{gdk, glib, prelude::*};
use std::{
    cell::RefCell,
    rc::Rc,
    sync::mpsc,
    time::{Duration, Instant},
};

pub fn activate(app: &gtk::Application) {
    if let Some(window) = app.active_window() {
        window.present();
        return;
    }

    if let Some(settings) = gtk::Settings::default() {
        settings.set_gtk_application_prefer_dark_theme(true);
        settings.set_gtk_enable_animations(false);
    }
    let css = gtk::CssProvider::new();
    css.load_from_data(include_str!("theme.css"));
    if let Some(display) = gdk::Display::default() {
        gtk::style_context_add_provider_for_display(
            &display,
            &css,
            gtk::STYLE_PROVIDER_PRIORITY_APPLICATION,
        );
    }

    let window = gtk::ApplicationWindow::builder()
        .application(app)
        .title("Monitor de sistema")
        .default_width(1180)
        .default_height(680)
        .build();
    window.add_css_class("monitor-window");
    window.set_icon_name(Some(crate::APP_ID));
    let title = label("Monitor de sistema", "window-title");
    let header = gtk::HeaderBar::builder().title_widget(&title).build();
    header.add_css_class("monitor-header");
    window.set_titlebar(Some(&header));

    let dashboard = dashboard::Dashboard::new();
    let process_page = processes::Processes::new(&window);
    let storage_page = maintenance::Storage::new(&window);
    let clean_page = maintenance::cleanup(&window);
    let apps_page = maintenance::installed(&window);

    let stack = gtk::Stack::new();
    stack.set_hexpand(true);
    stack.set_vexpand(true);
    stack.set_hhomogeneous(false);
    stack.set_vhomogeneous(false);

    let sidebar = vbox(8);
    sidebar.add_css_class("sidebar");
    sidebar.set_width_request(192);
    let mut pages = Vec::new();
    for (name, caption, icon, child) in [
        (
            "panel",
            "Panel",
            "view-grid-symbolic",
            dashboard.root.clone(),
        ),
        (
            "processes",
            "Procesos",
            "view-list-symbolic",
            process_page.root.clone(),
        ),
        (
            "storage",
            "Almacenamiento",
            "drive-harddisk-symbolic",
            storage_page.root.clone(),
        ),
        ("cleanup", "Limpieza", "user-trash-symbolic", clean_page),
        (
            "installed",
            "Aplicaciones",
            "application-x-executable-symbolic",
            apps_page.root,
        ),
    ] {
        stack.add_named(&child, Some(name));
        let button = gtk::ToggleButton::new();
        button.add_css_class("nav-button");
        let line = hbox(10);
        line.append(&gtk::Image::from_icon_name(icon));
        line.append(&label(caption, ""));
        button.set_child(Some(&line));
        button.connect_clicked({
            let stack = stack.downgrade();
            move |button| {
                if let Some(stack) = stack.upgrade() {
                    stack.set_visible_child_name(name);
                    button.set_active(true);
                }
            }
        });
        button.set_active(name == "panel");
        sidebar.append(&button);
        pages.push((name, button));
    }
    let filler = vbox(0);
    filler.set_vexpand(true);
    sidebar.append(&filler);
    let indicator = label("●  Leyendo métricas", "live");
    let cadence = label("", "muted");
    sidebar.append(&indicator);
    sidebar.append(&cadence);

    let root = hbox(0);
    root.append(&sidebar);
    root.append(&stack);
    window.set_child(Some(&root));

    dashboard.more.connect_clicked({
        let stack = stack.downgrade();
        move |_| {
            if let Some(stack) = stack.upgrade() {
                stack.set_visible_child_name("processes");
            }
        }
    });

    let refresh_installed = apps_page.refresh.downgrade();
    stack.connect_visible_child_name_notify(move |stack| {
        let current = stack.visible_child_name();
        for (name, button) in &pages {
            button.set_active(current.as_deref() == Some(*name));
        }
        if current.as_deref() == Some("installed")
            && let Some(refresh) = refresh_installed.upgrade()
            && refresh.is_sensitive()
        {
            refresh.emit_clicked();
        }
    });

    let (request, rx) = metrics::monitor();
    let ui_window = window.downgrade();
    let ui_stack = stack.downgrade();
    let mut previous = None;
    let mut pending = false;
    let mut next_sample = Instant::now();
    glib::timeout_add_local(Duration::from_millis(250), move || {
        let (Some(window), Some(stack)) = (ui_window.upgrade(), ui_stack.upgrade()) else {
            return glib::ControlFlow::Break;
        };
        let current = visible_sample(&window, &stack);
        if previous != current {
            previous = current;
            next_sample = Instant::now();
            if let Some(sample) = current {
                indicator.set_text("●  Leyendo métricas");
                cadence.set_text(&format!("Muestreo cada {} s", sample.interval().as_secs()));
            } else {
                indicator.set_text("Muestreo en pausa");
                cadence.set_text("");
            }
        }
        match rx.try_recv() {
            Ok(snapshot) => {
                pending = false;
                if current == Some(snapshot.sample) {
                    match snapshot.sample {
                        Sample::Panel => dashboard.update(&snapshot),
                        Sample::Processes => {
                            if let Some(rows) = snapshot.processes {
                                process_page.update(rows);
                            }
                        }
                        Sample::Storage => {
                            if let Some((volumes, drives)) = &snapshot.storage {
                                storage_page.update(volumes, drives);
                            }
                        }
                    }
                    indicator.set_text("●  En vivo");
                }
            }
            Err(mpsc::TryRecvError::Empty) => {}
            Err(mpsc::TryRecvError::Disconnected) => {
                indicator.set_text("Muestreo interrumpido");
                return glib::ControlFlow::Break;
            }
        }
        if let Some(sample) = current
            && !pending
            && Instant::now() >= next_sample
        {
            pending = request.try_send(sample).is_ok();
            next_sample = Instant::now() + sample.interval();
        }
        glib::ControlFlow::Continue
    });

    window.present();
}

fn visible_sample(window: &gtk::ApplicationWindow, stack: &gtk::Stack) -> Option<Sample> {
    let minimized = window
        .surface()
        .and_downcast::<gdk::Toplevel>()
        .is_some_and(|toplevel| toplevel.state().contains(gdk::ToplevelState::MINIMIZED));
    if !window.is_mapped() || minimized {
        return None;
    }
    match stack.visible_child_name().as_deref() {
        Some("panel") => Some(Sample::Panel),
        Some("processes") => Some(Sample::Processes),
        Some("storage") => Some(Sample::Storage),
        _ => None,
    }
}

fn vbox(spacing: i32) -> gtk::Box {
    gtk::Box::new(gtk::Orientation::Vertical, spacing)
}

fn hbox(spacing: i32) -> gtk::Box {
    gtk::Box::new(gtk::Orientation::Horizontal, spacing)
}

fn label(text: &str, class: &str) -> gtk::Label {
    let label = gtk::Label::new(Some(text));
    label.set_xalign(0.0);
    for class in class.split_whitespace() {
        label.add_css_class(class);
    }
    label
}

fn wrapped(text: &str, class: &str) -> gtk::Label {
    let label = label(text, class);
    label.set_wrap(true);
    label.set_wrap_mode(gtk::pango::WrapMode::WordChar);
    label
}

fn button(text: &str) -> gtk::Button {
    gtk::Button::with_label(text)
}

fn page(title: &str) -> gtk::Box {
    let page = vbox(16);
    page.add_css_class("page");
    page.append(&label(title, "page-title"));
    page
}

fn clear(container: &gtk::Box) {
    while let Some(child) = container.first_child() {
        container.remove(&child);
    }
}

fn scroll(child: &impl IsA<gtk::Widget>) -> gtk::ScrolledWindow {
    gtk::ScrolledWindow::builder()
        .hscrollbar_policy(gtk::PolicyType::Never)
        .vexpand(true)
        .child(child)
        .build()
}

fn empty(text: &str) -> gtk::Label {
    let text = wrapped(text, "empty");
    text.set_xalign(0.5);
    text
}

fn frame(content: &impl IsA<gtk::Widget>) -> gtk::Frame {
    let frame = gtk::Frame::builder().child(content).build();
    frame.add_css_class("outline");
    frame
}

fn bytes(value: u64) -> String {
    let mut count = value as f64;
    let units = ["B", "KiB", "MiB", "GiB", "TiB", "PiB"];
    let mut unit = 0;
    while count >= 1024. && unit < units.len() - 1 {
        count /= 1024.;
        unit += 1;
    }
    if unit == 0 {
        format!("{value} B")
    } else {
        format!("{:.1} {}", count, units[unit]).replace('.', ",")
    }
}

fn percent(value: f32) -> String {
    format!("{value:.1} %").replace('.', ",")
}

fn fraction(used: u64, total: u64) -> f64 {
    if total == 0 {
        0.
    } else {
        (used as f64 / total as f64).clamp(0., 1.)
    }
}

fn dialog(parent: &gtk::Window, title: &str) -> gtk::Dialog {
    let dialog = gtk::Dialog::builder()
        .title(title)
        .modal(true)
        .transient_for(parent)
        .default_width(460)
        .destroy_with_parent(true)
        .build();
    dialog.add_css_class("monitor-dialog");
    let content = dialog.content_area();
    content.add_css_class("dialog-content");
    content.set_spacing(12);
    dialog
}

fn confirmation(
    parent: &gtk::Window,
    title: &str,
    content: &impl IsA<gtk::Widget>,
    action: &str,
    done: impl FnOnce(bool) + 'static,
) {
    let dialog = dialog(parent, title);
    dialog.content_area().append(content);
    dialog.add_button("Cancelar", gtk::ResponseType::Cancel);
    dialog
        .add_button(action, gtk::ResponseType::Accept)
        .add_css_class("danger");
    dialog.set_default_response(gtk::ResponseType::Cancel);
    let mut_done = RefCell::new(Some(done));
    dialog.connect_response(move |dialog, response| {
        let Some(done) = mut_done.borrow_mut().take() else {
            return;
        };
        dialog.close();
        done(response == gtk::ResponseType::Accept);
    });
    dialog.present();
}

fn background<T: Send + 'static>(
    work: impl FnOnce() -> Result<T, String> + Send + 'static,
    done: impl FnOnce(Result<T, String>) + 'static,
) {
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let _ = tx.send(work());
    });
    let mut done = Some(done);
    glib::timeout_add_local(Duration::from_millis(100), move || {
        let result = match rx.try_recv() {
            Ok(result) => result,
            Err(mpsc::TryRecvError::Empty) => return glib::ControlFlow::Continue,
            Err(mpsc::TryRecvError::Disconnected) => Err("La operación se interrumpió.".into()),
        };
        if let Some(done) = done.take() {
            done(result);
        }
        glib::ControlFlow::Break
    });
}
