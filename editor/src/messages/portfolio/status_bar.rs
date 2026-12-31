#[cfg(not(target_family = "wasm"))]
use crate::application::desktop_version_name;
use crate::consts::{RENDER_STATUS_DELAY_MILLISECONDS, RENDER_STATUS_NAME_MAX_WIDTH};
use crate::messages::layout::utility_types::widget_prelude::*;
use crate::messages::portfolio::document::node_graph::utility_types::IncompleteCause;
use crate::messages::portfolio::document_export::utility_types::ExportProgress;
use crate::messages::prelude::*;
use crate::node_graph_executor::NodeGraphExecutor;

/// The right end of the status bar, with the active document's render status beside the version.
#[derive(Debug, Default)]
pub struct StatusBarInfo {
	/// The document last seen with work in progress and when that work was first seen, in milliseconds.
	working_since: Option<(DocumentId, u64)>,
	/// Whether each animation frame requests an update, to show the work in progress once it has gone on long enough.
	awaiting_delay: bool,
}

impl StatusBarInfo {
	pub fn update(
		&mut self,
		active_document: Option<(DocumentId, &DocumentMessageHandler)>,
		executor: &NodeGraphExecutor,
		exports: impl Iterator<Item = ExportProgress>,
		time: u64,
		responses: &mut VecDeque<Message>,
	) {
		// Work that carries on from an earlier update keeps its start time
		self.working_since = active_document
			.filter(|&(document_id, _)| executor.is_work_in_progress(document_id))
			.map(|(document_id, _)| self.working_since.filter(|&(working, _)| working == document_id).unwrap_or((document_id, time)));
		let show_work = self.working_since.is_some_and(|(_, start)| time.saturating_sub(start) >= RENDER_STATUS_DELAY_MILLISECONDS);
		self.await_delay(self.working_since.is_some() && !show_work, responses);

		let mut statuses: Vec<_> = exports.map(export_widgets).collect();
		if let Some((_, document)) = active_document {
			if show_work {
				statuses.push(work_widgets(document, executor));
			}

			let causes = [IncompleteCause::Stopped, IncompleteCause::Failed];
			let counts: Vec<_> = causes.into_iter().filter_map(|cause| incomplete_nodes_widget(document, cause)).collect();
			if !counts.is_empty() {
				statuses.push(counts);
			}
		}

		// A line sets the status apart from the hints, only while there's something to show
		let mut widgets = Vec::new();
		for status in statuses {
			let separator = if widgets.is_empty() { SeparatorStyle::Section } else { SeparatorStyle::Unrelated };
			widgets.push(Separator::new(separator).widget_instance());
			widgets.extend(status);
		}

		#[cfg(not(target_family = "wasm"))]
		{
			widgets.push(Separator::new(SeparatorStyle::Unrelated).widget_instance());
			widgets.push(TextLabel::new(desktop_version_name()).disabled(true).widget_instance());
		}

		responses.add(LayoutMessage::SendLayout {
			layout: Layout(vec![LayoutGroup::row(widgets)]),
			layout_target: LayoutTarget::StatusBarInfo,
		});
	}

	fn await_delay(&mut self, awaiting_delay: bool, responses: &mut VecDeque<Message>) {
		if self.awaiting_delay == awaiting_delay {
			return;
		}
		self.awaiting_delay = awaiting_delay;

		let (on, send) = (EventMessage::AnimationFrame, Box::new(PortfolioMessage::RequestStatusBarInfoLayout.into()));
		responses.add(match awaiting_delay {
			true => BroadcastMessage::SubscribeEvent { on, send },
			false => BroadcastMessage::UnsubscribeEvent { on, send },
		});
	}
}

/// A button counting the nodes left without a complete result by this cause, if there are any.
fn incomplete_nodes_widget(document: &DocumentMessageHandler, cause: IncompleteCause) -> Option<WidgetInstance> {
	let count = document.node_graph_handler.incomplete_node_paths(cause, &document.network_interface).len();
	if count == 0 {
		return None;
	}
	let nodes = if count == 1 { "1 Node".to_string() } else { format!("{count} Nodes") };

	// Only a failure is a problem to warn about, since stopping work is the user's own choice
	let button = match cause {
		IncompleteCause::Failed => TextButton::new(format!("{nodes} Failed"))
			.icon("Warning")
			.error(true)
			.tooltip_description("Part of the artwork may be missing or incorrect. Click to find what failed in the node graph."),
		IncompleteCause::Stopped => TextButton::new(format!("{nodes} Stopped"))
			.icon("Stopped")
			.tooltip_description("You stopped this work, so part of the artwork is unfinished. Click to find where in the node graph."),
	};
	let button = button.flush(true).narrow(true).on_update(move |_| DocumentMessage::ShowIncompleteNodesInGraph { cause }.into());
	Some(button.widget_instance())
}

/// The export in progress, which can be stopped early.
fn export_widgets(export: ExportProgress) -> Vec<WidgetInstance> {
	let ExportProgress { id, name, label, fraction } = export;

	vec![
		TextLabel::new(label).disabled(true).tooltip_label(name).widget_instance(),
		Separator::new(SeparatorStyle::Related).widget_instance(),
		IconButton::new("CloseX", 16)
			.tooltip_label("Stop Early")
			.tooltip_description("Stop exporting the animation, keeping the frames rendered so far.")
			.on_update(move |_| DocumentExportMessage::StopEarly { id }.into())
			.widget_instance(),
		Separator::new(SeparatorStyle::Related).widget_instance(),
		ProgressBar::new(Some(fraction)).widget_instance(),
	]
}

/// The work in progress, which can be stopped if a node reports how far along it is.
fn work_widgets(document: &DocumentMessageHandler, executor: &NodeGraphExecutor) -> Vec<WidgetInstance> {
	let reporting_node = executor.first_node_progress().and_then(|(path, progress)| Some((path, path.split_last()?, progress)));
	let Some((node_path, (node, network_path), progress)) = reporting_node else {
		return vec![TextLabel::new("Rendering…").disabled(true).widget_instance(), ProgressBar::new(None).widget_instance()];
	};

	let node_path = node_path.to_vec();

	vec![
		TextLabel::new(document.network_interface.display_name(node, network_path))
			.disabled(true)
			.sizing(WidgetSizing::default().max_width(RENDER_STATUS_NAME_MAX_WIDTH))
			.widget_instance(),
		Separator::new(SeparatorStyle::Related).widget_instance(),
		IconButton::new("CloseX", 16)
			.tooltip_description("Stop the work in progress, keeping its result so far.")
			.on_update(move |_| PortfolioMessage::CancelNodeWork { node_path: node_path.clone() }.into())
			.widget_instance(),
		Separator::new(SeparatorStyle::Related).widget_instance(),
		ProgressBar::new(Some(progress)).widget_instance(),
	]
}
