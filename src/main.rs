use gtk::prelude::*;

mod cleanup;
mod metrics;
mod packages;
mod storage;
mod ui;

fn main() -> gtk::glib::ExitCode {
    let app = gtk::Application::builder()
        .application_id("io.github.Gabi14544.MonitorDeSistema")
        .build();
    app.connect_activate(ui::activate);
    app.run()
}
