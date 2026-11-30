use gtk::prelude::*;

mod cleanup;
mod metrics;
mod packages;
mod storage;
mod ui;

const APP_ID: &str = "io.github.Gabi14544.MonitorDeSistema";

fn main() -> gtk::glib::ExitCode {
    if std::env::var_os("GSK_RENDERER").is_none() {
        // GDK can probe OpenGL on X11 even when GSK renders with Cairo.
        let (gl_option, disable_gl) = if gtk::minor_version() >= 16 {
            ("GDK_DISABLE", "gl")
        } else {
            ("GDK_DEBUG", "gl-disable")
        };
        // SAFETY: the program has not initialized GTK or started any threads.
        unsafe {
            std::env::set_var("GSK_RENDERER", "cairo");
            if std::env::var_os(gl_option).is_none() {
                std::env::set_var(gl_option, disable_gl);
            }
        }
    }

    let app = gtk::Application::builder().application_id(APP_ID).build();
    app.connect_activate(ui::activate);
    app.run()
}
