use crate::live::{Activity, PREVIEW_BYTES, Review};
use omarchycode::{Output, ToolState};

/// Follows the events of a turn for those who look at it from elsewhere.
#[derive(Default)]
pub(crate) struct Watch {
    pub now: Activity,
    /// The message is over. It stays until the next one begins.
    over: bool,
}

impl Watch {
    // Keep the newest contiguous UTF-8 suffix, even for one very large chunk.
    fn append(&mut self, part: &str) {
        if std::mem::take(&mut self.over) {
            self.now.preview.clear();
            self.now.clipped = false;
        }
        let excess = self
            .now
            .preview
            .len()
            .saturating_add(part.len())
            .saturating_sub(PREVIEW_BYTES);
        if excess > 0 {
            self.now.clipped = true;
            if excess >= self.now.preview.len() {
                let skip = part.ceil_char_boundary(excess.saturating_sub(self.now.preview.len()));
                self.now.preview.clear();
                self.now
                    .preview
                    .push_str(part.get(skip..).unwrap_or_default());
                return;
            }
            self.now
                .preview
                .drain(..self.now.preview.ceil_char_boundary(excess));
        }
        self.now.preview.push_str(part);
    }

    pub(crate) fn observe(&mut self, event: Output<'_>, review_tools: bool) {
        match event {
            Output::Preview(text) | Output::Text(text) => self.append(text),
            Output::NextMessage => self.over = true,
            Output::Tool(tool) => {
                self.over |= tool.number > self.now.tools;
                self.now.tools = self.now.tools.max(tool.number);
                self.now.last_tool.clone_from(&tool.name);
                if tool.state == ToolState::Completed {
                    self.now.completed = self.now.completed.saturating_add(1);
                } else if tool.state.problem() {
                    self.now.problems = self.now.problems.saturating_add(1);
                }
            }
            Output::Permission(request) => {
                self.now.waiting = request.is_some();
                self.now.review = request
                    .filter(|p| review_tools && !p.is_question())
                    .map(|p| Review {
                        ticket: p.ticket.clone(),
                        what: p.what.clone(),
                    });
            }
            // Progress can contain diagnostics. The final answer belongs to history.
            Output::Progress(_)
            | Output::Confirmed(_)
            | Output::Context(_)
            | Output::Plan(_)
            | Output::Usage(_)
            | Output::Meter(_) => {}
        }
    }
}
