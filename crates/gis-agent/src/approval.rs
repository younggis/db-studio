//! Shared approval gate for embedded and headless callers.
use super::{AgentSession, PlanStepStatus};

impl AgentSession {
    /// Consume only the pending checkpoint belonging to this exact run.
    pub fn resolve_checkpoint_by_id(
        &mut self,
        run_id: &str,
        checkpoint_id: &str,
        approved: bool,
    ) -> Result<(), String> {
        if !self.running || self.run_id.as_deref() != Some(run_id) {
            return Err("运行已结束或审批已过期".into());
        }
        let index = self
            .checkpoints
            .iter()
            .position(|cp| cp.id == checkpoint_id && cp.approved.is_none())
            .ok_or("检查点不存在或已经处理")?;
        let cp = &self.checkpoints[index];
        let waiting = if cp.option_continue {
            self.paused
        } else {
            self.plan.iter().any(|s| {
                s.step_id == cp.step_id
                    && s.status == PlanStepStatus::WaitingApproval
                    && s.tool_name == cp.tool_name
                    && s.risk == cp.risk
            })
        };
        if !waiting {
            return Err("当前步骤与待审批内容不匹配".into());
        }
        self.apply_checkpoint(index, approved);
        Ok(())
    }

    /// Compatibility for synchronous callers holding the current snapshot.
    pub fn resolve_checkpoint(&mut self, index: usize, approved: bool) {
        if let (Some(run), Some(cp)) = (self.run_id.clone(), self.checkpoints.get(index)) {
            let _ = self.resolve_checkpoint_by_id(&run, &cp.id.clone(), approved);
        }
    }

    fn apply_checkpoint(&mut self, index: usize, approved: bool) {
        if let Some(cp) = self.checkpoints.get(index).cloned() {
            self.checkpoints.remove(index);
            self.log(
                "approval",
                format!(
                    "检查点 {} {}（{}）",
                    cp.id,
                    if approved { "已批准" } else { "已拒绝" },
                    cp.tool_name
                ),
            );
            if cp.option_continue {
                if approved {
                    self.paused = false;
                } else {
                    self.abort_run("用户在暂停确认时取消运行");
                }
            } else if !cp.step_id.is_empty() {
                if let Some(step) = self.plan.iter_mut().find(|s| s.step_id == cp.step_id) {
                    if approved {
                        step.status = PlanStepStatus::Pending;
                        self.approved_steps.insert(cp.step_id.clone());
                    } else {
                        step.status = PlanStepStatus::Skipped;
                        step.summary = Some("用户拒绝执行".into());
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::RiskLevel;

    #[test]
    fn changing_pending_parameters_invalidates_previous_approval() {
        let mut session = AgentSession::new();
        session.register_file_deferred("test.geojson", "test");
        session.start_plan("生成500米缓冲区", "L1").unwrap();
        session.process_plan(false);
        let run = session.run_id.clone().unwrap();
        let old = session.checkpoints[0].id.clone();
        session.steer("请改为 300 米缓冲区");
        assert!(session.resolve_checkpoint_by_id(&run, &old, true).is_err());
        assert!(session.checkpoints[0].summary.contains("300"));
        let current = session.checkpoints[0].id.clone();
        session
            .resolve_checkpoint_by_id(&run, &current, true)
            .unwrap();
        assert_eq!(session.approved_steps.len(), 1);
        let _ = std::fs::remove_dir(&session.temp_dir);
    }

    #[test]
    fn approval_is_bound_to_run_and_rejected_output_blocks_dependents() {
        let mut session = AgentSession::new();
        session.begin_run("test").unwrap();
        session.add_plan_step(
            "first",
            "gis_buffer",
            RiskLevel::L2,
            Default::default(),
            vec!["L1".into()],
            Some("T1".into()),
            vec![],
        );
        let first = session.plan[0].step_id.clone();
        session.add_plan_step(
            "second",
            "gis_buffer",
            RiskLevel::L2,
            Default::default(),
            vec!["T1".into()],
            Some("T2".into()),
            vec![first],
        );
        session.process_plan(false);
        let run = session.run_id.clone().unwrap();
        let cp = session.checkpoints[0].id.clone();
        assert!(session.resolve_checkpoint_by_id("old", &cp, true).is_err());
        assert!(session.resolve_checkpoint_by_id(&run, "0", true).is_err());
        assert_eq!(session.checkpoints.len(), 1);
        session.resolve_checkpoint_by_id(&run, &cp, false).unwrap();
        assert!(session.resolve_checkpoint_by_id(&run, &cp, true).is_err());
        session.process_plan(false);
        assert!(session.checkpoints.is_empty());
        assert!(session
            .plan
            .iter()
            .all(|s| s.status == PlanStepStatus::Skipped));
        let _ = std::fs::remove_dir(&session.temp_dir);
    }
}
