//! A bot's engine has the pages of a PDF looked at that are pictures. See "Scanned pages" in
//! `PROTOCOL.md`.

use super::*;
use crate::scan::{self, Job};

impl Core {
    /// The engine reads the PDF at `path`, which the permissions allowed it, and asks for the
    /// words in its pictures. They are looked for on a thread of its own.
    pub(super) fn on_recognise(&mut self, bot: &str, request: String, path: &str) {
        let Some(r) = self.engines.get_mut(bot) else {
            return;
        };
        let generation = r.generation;
        // The one before it, if it still runs, was given up by the engine.
        r.scan = None;
        if !r.busy || r.aborted {
            let why = Err("no turn is running".to_owned());
            return self.on_recognised(bot, generation, request, why);
        }
        let engine = engine_program();
        let mut open = match self.limited_command(bot, "scan", &engine) {
            Ok(open) => open,
            Err(why) => return self.on_recognised(bot, generation, request, Err(why)),
        };
        open.arg(scan::OPEN).arg(path);
        let (job, over) = Job::new(request.clone());
        if let Some(r) = self.engines.get_mut(bot) {
            r.scan = Some(job);
        }
        let (bot, tx) = (bot.to_owned(), self.tx.clone());
        thread::spawn(move || {
            let (of, asked, tell) = (bot.clone(), request.clone(), tx.clone());
            let result = scan::look(open, &engine, &over, move |text| {
                let _ = tell.send(Msg::ScanWaits {
                    bot: of.clone(),
                    generation,
                    request: asked.clone(),
                    text,
                });
            });
            let _ = tx.send(Msg::Recognised {
                bot,
                generation,
                request,
                result,
            });
        });
    }

    /// Tells the person what the look `request` waits for, unless it is over or was stopped.
    pub(super) fn on_scan_waits(
        &mut self,
        bot: &str,
        generation: u64,
        request: &str,
        text: &'static str,
    ) {
        let Some(r) = self.engines.get(bot) else {
            return;
        };
        let waits = r.scan.as_ref().is_some_and(|job| job.request == request);
        if r.generation == generation && r.busy && !r.aborted && waits {
            let conversation = r.conversation.clone();
            self.record(bot, &conversation, json!({"type": "notice", "text": text}));
        }
    }

    pub(super) fn on_recognised(
        &mut self,
        bot: &str,
        generation: u64,
        request: String,
        result: Result<String, String>,
    ) {
        if self.engines.get(bot).map(|r| r.generation) != Some(generation) {
            return;
        }
        let (output, error) = match result {
            Ok(output) => (Some(output), None),
            Err(error) => (None, Some(error)),
        };
        let op = Op::RecogniseResult {
            request,
            output,
            error,
        };
        if let Err((_, e)) = self.send_op(bot, op, Waiter::Quiet) {
            log!("bot {bot}: recognise result not sent: {e}");
        }
    }
}
