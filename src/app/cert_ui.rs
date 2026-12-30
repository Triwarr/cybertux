//! A certificate that no authority vouches for: the user looks at it once, and from then on
//! it has to stay the same.

use super::dialogs::{answer, buttons, careful_buttons, new_question, sure_id};
use super::*;
use crate::cert::{CertIssue, Trouble};

/// What the user has to decide: about which certificate, to connect with what.
pub(super) type CertPrompt = (CertIssue, Bookmark, Login);

/// Four groups of hex per part, over two lines, so it can be compared with what the server's owner says.
fn lines(fingerprint: &str) -> String {
    let v: Vec<&str> = fingerprint.split(':').collect();
    v.chunks(16).map(|c| c.join(":")).collect::<Vec<_>>().join("\n")
}

impl CyberTuxApp {
    pub(super) fn cert_dialog(&mut self, ctx: &egui::Context) {
        let press = self.press(Dlg::Cert);
        let Some((issue, bm, _)) = &self.cert_prompt else { return };
        let sure = sure_id();
        new_question(ctx, &format!("{} {} {:?}", issue.host, issue.fingerprint, issue.trouble));
        let careful = issue.before.is_some();
        let mut clicked = None;
        modal(Id::unique("cert_prompt")).show(ctx, |ui| {
            ui.set_width(480.0);
            match &issue.before {
                Some(_) if issue.only_date() => {
                    if issue.trouble == Some(Trouble::Expired) {
                        ui.heading(RichText::new("The certificate has expired").color(error()));
                        ui.label(format!("You trusted this certificate of {}, but {}. The server's administrator should make a new one: the longer a certificate is used, the greater the chance that someone else has its key.", issue.host, issue.why));
                    } else {
                        ui.heading(RichText::new("The dates of the certificate aren't right").color(error()));
                        ui.label(format!("You trusted this certificate of {}, but {}", issue.host, issue.why));
                    }
                    ui.add_space(6.0);
                    ui.label(RichText::new("SHA-256 fingerprint, the same as before").small().color(muted()));
                }
                Some(old) => {
                    ui.heading(RichText::new("The certificate has changed").color(error()));
                    ui.label(format!("{} shows another certificate than the one you trusted. Someone could be intercepting your connection, or the server got a new certificate. Ask the server's administrator if you aren't sure.", issue.host));
                    if issue.why.is_empty() {
                        ui.label("A well-known authority vouches for the new one.");
                    } else {
                        ui.label(format!("About the new one: {}.", issue.why));
                    }
                    ui.add_space(6.0);
                    ui.label(RichText::new("You trusted").small().color(muted()));
                    ui.label(RichText::new(lines(old)).monospace().size(12.0));
                    ui.add_space(4.0);
                    ui.label(RichText::new("The server shows now").small().color(muted()));
                }
                None => {
                    ui.heading("Unknown certificate");
                    ui.label(format!("{} can't prove who it is: {}. For your own server that can be fine. Compare the fingerprint with what the administrator says.", issue.host, issue.why));
                    ui.add_space(6.0);
                    ui.label(RichText::new("SHA-256 fingerprint").small().color(muted()));
                }
            }
            ui.label(RichText::new(lines(&issue.fingerprint)).monospace().size(12.0));
            ui.add_space(4.0);
            let what = if self.bookmarks.iter().any(|b| b.id == bm.id) { "this bookmark" } else { "this server" };
            ui.label(RichText::new(format!("CyberTux remembers it for {what}, and warns you when it changes.")).small().color(muted()));
            ui.add_space(8.0);
            clicked = if issue.only_date() {
                careful_buttons(ui, sure, "I know that, and want to keep using it", "Trust it anyway and connect")
            } else if careful {
                careful_buttons(ui, sure, "I've checked that this is the server's new certificate", "Trust the new one and connect")
            } else {
                ui.separator();
                buttons(ui, "Trust and connect", None, &["Cancel"])
            };
        });
        let no = press.esc || press.enter && careful;
        if no {
            ctx.data_mut(|d| d.remove::<bool>(sure));
        }
        // Enter never says yes to this one: it has to be read first.
        match answer(clicked, false, no) {
            Some(true) => {
                if let Some((issue, mut bm, login)) = self.cert_prompt.take() {
                    if issue.why.is_empty() {
                        // From now on it's like any other server.
                        bm.cert.clear();
                    } else {
                        bm.pin_cert(&issue.pin());
                    }
                    if let Err(e) = self.remember_cert(&bm) {
                        self.error = Some((format!("What you trust can't be saved, so CyberTux didn't connect: {e:#}"), false));
                        self.status = "Not connected".into();
                        return;
                    }
                    self.connect(bm, login, None);
                }
            }
            Some(false) => {
                self.cert_prompt = None;
                self.status = "Cancelled".into();
            }
            None => {}
        }
    }

    /// Keep the certificate with the bookmark, and with the server in the history.
    fn remember_cert(&mut self, bm: &Bookmark) -> anyhow::Result<()> {
        if let Some(i) = self.bookmarks.iter().position(|b| b.id == bm.id) {
            let old = std::mem::replace(&mut self.bookmarks[i].cert, bm.cert.clone());
            if let Err(e) = store::save_bookmarks(&self.bookmarks) {
                self.bookmarks[i].cert = old;
                return Err(e);
            }
        }
        let mut changed = false;
        for h in self.history.iter_mut().filter(|h| h.host.eq_ignore_ascii_case(&bm.host) && h.port == bm.port && h.protocol == bm.protocol && h.username == bm.username) {
            changed |= h.cert != bm.cert;
            h.cert = bm.cert.clone();
        }
        if changed {
            if let Err(e) = store::save_history(&self.history) {
                self.status = format!("The history wasn't saved: {e}");
            }
        }
        Ok(())
    }

    /// Typed again instead of chosen from the list: the certificate is still known.
    pub(super) fn known_cert(&self, bm: &mut Bookmark) {
        if matches!(bm.protocol, Protocol::Ftps | Protocol::WebDavs) && bm.pinned_cert().is_none() {
            if let Some(b) = self.bookmarks.iter().chain(&self.history).find(|b| b.protocol == bm.protocol && b.host.eq_ignore_ascii_case(bm.host.trim()) && b.port == bm.port && b.username == bm.username && b.pinned_cert().is_some()) {
                bm.cert = b.cert.clone();
            }
        }
    }

    /// In the bookmark window: the certificate that's trusted.
    pub(super) fn cert_row(ui: &mut egui::Ui, bm: &mut Bookmark) {
        let Some(crate::cert::Pin { fingerprint: print, despite }) = bm.pinned_cert() else { return };
        ui.label("Certificate");
        ui.horizontal(|ui| {
            ui.label(RichText::new(format!("{}…", print.chars().take(23).collect::<String>())).monospace().size(12.0)).on_hover_text(format!("You trust this certificate{} (SHA-256):\n{}", if despite.is_some() { ", though its dates aren't right" } else { "" }, lines(&print)));
            if ui.small_button("Forget").on_hover_text("CyberTux asks again the next time it connects").clicked() {
                bm.cert.clear();
            }
        });
        ui.end_row();
    }
}
