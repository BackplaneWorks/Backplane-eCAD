//! The plan's decisions from the menu and the palette. They are the person's: a program that asks for one of
//! the four approvals by `RunAction` is refused before it gets here, as in KiCad.
use super::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::editors::pane) enum Choice {
    Accept,
    Reject,
    MoveToLayer,
    ApproveLayer,
    RejectLayer,
}

const NONE_PICKED: &str = "Pick a corridor or plane first";

impl View {
    /// What is decided, or why nothing can be. `None` asks for a layer first.
    fn chosen(&self, choice: Choice) -> Result<Option<Decision>, String> {
        let ids = self.selected.clone();
        let planned = self.plan.corridors.iter().map(|c| &c.layer).chain(self.plan.planes.iter().map(|p| &p.layer)).any(|l| *l == self.layer);
        match choice {
            Choice::ApproveLayer | Choice::RejectLayer if !planned => Err(format!("Nothing is planned on {}", self.layer)),
            Choice::ApproveLayer => Ok(Some(Decision::ApproveLayer(self.layer.clone()))),
            Choice::RejectLayer => Ok(Some(Decision::RejectLayer(self.layer.clone()))),
            _ if ids.is_empty() => Err(NONE_PICKED.into()),
            Choice::Accept => Ok(Some(Decision::Approve(ids))),
            Choice::Reject => Ok(Some(Decision::Reject(ids))),
            Choice::MoveToLayer => Ok(None),
        }
    }
}

impl KicadBloodPane {
    pub(in crate::editors::pane) fn plan_choice(&mut self, choice: Choice, cx: &mut Context<Self>) -> Result<(), String> {
        if self.mode() != EditorMode::Pcb {
            return Err("The routing plan belongs to the board".into());
        }
        if !self.ui.plan.is_open {
            // Nobody decides about what they do not see.
            self.ui.plan.is_open = true;
            self.show_plan();
            self.watch_plan(cx);
        }
        let Some(view) = self.ui.plan.view.clone() else {
            return Err(self.ui.plan.error.clone().unwrap_or_else(|| "This board has no routing plan yet".into()));
        };
        match view.chosen(choice)? {
            Some(decision) => self.plan_action(UiAction::DecidePlan(decision), cx),
            None => self.ask(Ask::PlanLayer { ids: view.selected.clone() }, ""),
        }
        Ok(())
    }
    /// The layers the picked items can go to: all but the one that they are all on.
    pub(in crate::editors::pane) fn plan_layers(&self, ids: &BTreeSet<String>) -> Vec<String> {
        let Some(view) = &self.ui.plan.view else { return vec![] };
        let on: BTreeSet<&str> = ids.iter().filter_map(|id| view.plan.layer_of(id)).collect();
        view.board.stack.iter().filter(|l| !(on.len() == 1 && on.contains(l.as_str()))).cloned().collect()
    }
    pub(in crate::editors::pane) fn plan_layer_answer(&mut self, ids: BTreeSet<String>, layer: String) {
        if !self.plan_layers(&ids).contains(&layer) {
            self.message = Some(format!("{layer} is not another copper layer of this board"));
            return self.ask(Ask::PlanLayer { ids }, layer);
        }
        self.decide_plan(&Decision::Shape(Change::ToLayer { ids, layer }));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::plan::{Plan, Status};
    use core::prelude::v1::test;

    fn view(picked: &[&str], layer: &str) -> View {
        let plan = Plan::parse(r#"{"format":1,"board":"a.kicad_pcb","revision":1,
            "groups":[{"id":"g","name":"G","nets":["A"]}],
            "corridors":[{"id":"c-1","group":"g","layer":"F.Cu","path":[[0,0],[9,0]],"width":1,"status":"proposed"},
                         {"id":"c-2","group":"g","layer":"B.Cu","path":[[0,0],[9,0]],"width":1,"status":"proposed"}]}"#).unwrap();
        View { plan, layer: layer.into(), selected: picked.iter().map(|p| p.to_string()).collect(), ..Default::default() }
    }
    #[test]
    fn each_decides_about_what_is_picked_or_the_layer() {
        let v = view(&["c-1"], "B.Cu");
        let after = |c| v.plan.decide(&v.chosen(c).unwrap().unwrap()).unwrap().corridors.iter().map(|c| c.status).collect::<Vec<_>>();
        assert_eq!(after(Choice::Accept), [Status::Approved, Status::Proposed]);
        assert_eq!(after(Choice::Reject), [Status::Rejected, Status::Proposed]);
        assert_eq!(after(Choice::ApproveLayer), [Status::Proposed, Status::Approved]);
        assert_eq!(after(Choice::RejectLayer), [Status::Proposed, Status::Rejected]);
        // It asks where to first.
        assert_eq!(v.chosen(Choice::MoveToLayer), Ok(None));
    }
    #[test]
    fn nothing_is_decided_about_nothing() {
        for c in [Choice::Accept, Choice::Reject, Choice::MoveToLayer] {
            assert_eq!(view(&[], "F.Cu").chosen(c), Err(NONE_PICKED.into()));
        }
        assert_eq!(view(&["c-1"], "In1.Cu").chosen(Choice::ApproveLayer), Err("Nothing is planned on In1.Cu".into()));
    }
}
