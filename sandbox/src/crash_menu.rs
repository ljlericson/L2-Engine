//! Tells the player about a crash the next time they start the game.

use l2_engine::{
    Engine, crash, files,
    ui::{Align, Style, TextStyle, Ui},
};

use crate::{
    Sandbox,
    game_ui::{MenuPage, menu_styles, muted, wide_button},
};

impl Sandbox {
    /// Looks for reports that the player has not seen, and shows the latest one.
    pub fn look_for_crashes(&mut self, engine: &mut Engine) {
        let mut reports = crash::unseen(&engine.files).into_iter();
        self.crash = reports.next();
        for older in reports {
            let _ = older.dismiss();
        }
        // Developers see crashes when they happen.
        if self.crash.is_some() && engine.files.is_installed() {
            self.set_menu(engine, Some(MenuPage::Crash));
        }
    }

    pub fn show_crash(&mut self, engine: &mut Engine, ui: &mut Ui) {
        let Some(report) = self.crash.clone() else {
            self.set_menu(engine, None);
            return;
        };
        let (shade, panel) = menu_styles(ui, 620.0);
        let title = TextStyle {
            size: 28.0,
            weight: 600,
            align: Align::Center,
            ..ui.theme.text
        };
        ui.modal(shade, |ui| {
            ui.container(panel, |ui| {
                ui.text("The game crashed the last time", title);
                ui.label(
                    "Sorry about that! There is a report that can help to solve the problem. It \
                     has not been sent to anyone, but you can pass it on.",
                );
                ui.text(format!("Problem: {}", report.problem()), muted(ui));
                ui.container(Style::row(8.0), |ui| {
                    if wide_button(ui, "Copy the report", 3) {
                        engine.copy_text(&*report.text);
                        self.notify("The report is in the clipboard".into());
                        self.play_click(engine);
                    }
                    if wide_button(ui, "Show the file", 3) {
                        // Windows would open the file itself in a text editor.
                        let directory = report.path.parent().unwrap_or(&report.path);
                        if let Err(error) = files::show(directory) {
                            self.notify(error.to_string());
                        }
                        self.play_click(engine);
                    }
                    if wide_button(ui, "Continue", 3) {
                        self.play_click(engine);
                        self.set_menu(engine, None);
                    }
                });
            });
        });
    }

    /// The player has seen the report.
    pub fn close_crash(&mut self) {
        if let Some(report) = self.crash.take()
            && let Err(error) = report.dismiss()
        {
            log::warn!("could not rename a crash report: {error}");
        }
    }
}
