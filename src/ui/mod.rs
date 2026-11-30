mod dashboard;
mod maintenance;
mod processes;

use crate::metrics;
use gtk::{gdk, glib, prelude::*};
use std::{cell::RefCell, rc::Rc, sync::mpsc, time::Duration};

pub fn activate(app: &gtk::Application) {
    if let Some(window) = app.active_window() {
        window.present();
        return;
    }

    if let Some(settings) = gtk::Settings::default() {
        settings.set_gtk_application_prefer_dark_theme(true);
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
    sidebar.append(&indicator);
    sidebar.append(&label("Muestreo cada 2 s", "muted"));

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

    let latest = Rc::new(RefCell::new(None::<metrics::Snapshot>));
    let refresh_processes = process_page.clone();
    let refresh_installed = apps_page.refresh.downgrade();
    let read_snapshot = latest.clone();
    stack.connect_visible_child_name_notify(move |stack| {
        let current = stack.visible_child_name();
        for (name, button) in &pages {
            button.set_active(current.as_deref() == Some(*name));
        }
        match current.as_deref() {
            Some("processes") => {
                if let Some(snapshot) = read_snapshot.borrow().as_ref() {
                    refresh_processes.update(&snapshot.processes);
                }
            }
            Some("installed") => {
                if let Some(refresh) = refresh_installed.upgrade()
                    && refresh.is_sensitive()
                {
                    refresh.emit_clicked();
                }
            }
            _ => {}
        }
    });

    let rx = metrics::monitor();
    let ui_window = window.downgrade();
    let ui_stack = stack.downgrade();
    glib::timeout_add_local(Duration::from_millis(250), move || {
        if ui_window.upgrade().is_none() {
            return glib::ControlFlow::Break;
        }
        match rx.try_recv() {
            Ok(snapshot) => {
                dashboard.update(&snapshot);
                if let Some((volumes, drives)) = &snapshot.storage {
                    storage_page.update(volumes, drives);
                }
                if ui_stack
                    .upgrade()
                    .and_then(|stack| stack.visible_child_name())
                    .as_deref()
                    == Some("processes")
                {
                    process_page.update(&snapshot.processes);
                }
                indicator.set_text("●  En vivo");
                *latest.borrow_mut() = Some(snapshot);
            }
            Err(mpsc::TryRecvError::Empty) => {}
            Err(mpsc::TryRecvError::Disconnected) => {
                indicator.set_text("Muestreo interrumpido");
                return glib::ControlFlow::Break;
            }
        }
        glib::ControlFlow::Continue
    });

    window.present();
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
