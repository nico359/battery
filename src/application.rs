/* application.rs
 *
 * Copyright 2026 nico359
 *
 * This program is free software: you can redistribute it and/or modify
 * it under the terms of the GNU General Public License as published by
 * the Free Software Foundation, either version 3 of the License, or
 * (at your option) any later version.
 *
 * This program is distributed in the hope that it will be useful,
 * but WITHOUT ANY WARRANTY; without even the implied warranty of
 * MERCHANTABILITY or FITNESS FOR A PARTICULAR PURPOSE.  See the
 * GNU General Public License for more details.
 *
 * You should have received a copy of the GNU General Public License
 * along with this program.  If not, see <https://www.gnu.org/licenses/>.
 *
 * SPDX-License-Identifier: GPL-3.0-or-later
 */

use gettextrs::gettext;
use adw::prelude::*;
use adw::subclass::prelude::*;
use gtk::{gio, glib};

use crate::config::VERSION;
use crate::window::build_window;

mod imp {
    use super::*;

    #[derive(Debug, Default)]
    pub struct BatteryApplication {}

    #[glib::object_subclass]
    impl ObjectSubclass for BatteryApplication {
        const NAME: &'static str = "BatteryApplication";
        type Type = super::BatteryApplication;
        type ParentType = adw::Application;
    }

    impl ObjectImpl for BatteryApplication {
        fn constructed(&self) {
            self.parent_constructed();
            let obj = self.obj();
            obj.setup_gactions();
            obj.set_accels_for_action("app.quit", &["<control>q"]);
        }
    }

    impl ApplicationImpl for BatteryApplication {
        // We connect to the activate callback to create a window when the application
        // has been launched. Additionally, this callback notifies us when the user
        // tries to launch a "second instance" of the application. When they try
        // to do that, we'll just present any existing window.
        fn activate(&self) {
            let application = self.obj();
            // Get the current window or create one if necessary
            let window = application.active_window().unwrap_or_else(|| {
                let window = build_window(&*application);
                window.upcast()
            });

            // Ask the window manager/compositor to present the window
            window.present();
        }
    }

    impl GtkApplicationImpl for BatteryApplication {}
    impl AdwApplicationImpl for BatteryApplication {}
}

glib::wrapper! {
    pub struct BatteryApplication(ObjectSubclass<imp::BatteryApplication>)
        @extends gio::Application, gtk::Application, adw::Application,
        @implements gio::ActionGroup, gio::ActionMap;
}

impl BatteryApplication {
    pub fn new(application_id: &str, flags: &gio::ApplicationFlags) -> Self {
        glib::Object::builder()
            .property("application-id", application_id)
            .property("flags", flags)
            .property("resource-base-path", "/io/github/nico359/battery")
            .build()
    }

    fn setup_gactions(&self) {
        let quit_action = gio::ActionEntry::builder("quit")
            .activate(move |app: &Self, _, _| app.quit())
            .build();
        let about_action = gio::ActionEntry::builder("about")
            .activate(move |app: &Self, _, _| app.show_about())
            .build();
        self.add_action_entries([quit_action, about_action]);
    }

    fn show_about(&self) {
        let window = self.active_window().unwrap();
        let about = adw::AboutDialog::builder()
            .application_name("Battery")
            .application_icon("io.github.nico359.battery")
            .developer_name("nico359")
            .version(VERSION)
            .developers(vec!["nico359", "OpenCode (DeepSeek V4.1 Flash)"])
            .comments("Control battery charge limit and charging current on FuriOS phones.\n\nBuilt with the assistance of AI (OpenCode with DeepSeek).")
            .website("https://github.com/nico359/battery")
            .issue_url("https://github.com/nico359/battery/issues")
            .license_type(gtk::License::Gpl30)
            // Translators: Replace "translator-credits" with your name/username, and optionally an email or URL.
            .translator_credits(&gettext("translator-credits"))
            .copyright("© 2026 nico359")
            .build();

        about.add_credit_section(
            Some(&gettext("Credits")),
            &["LACT for the Flatpak daemon setup approach https://github.com/ilya-zlobintsev/LACT"],
        );

        about.present(Some(&window));
    }
}
