//! `tracker.*` and `task.*` calls (spec 020 contracts/rpc.md "Client
//! API"): sent only to daemons that negotiated `tasks`; others get
//! `TASKS_UNSUPPORTED` locally.

use divider_proto::RpcError;
use divider_proto::rpc::{capability, code, method};
use divider_proto::task::{
    RemoveOptions, RepoInfo, TaskArmParams, TaskArmResult, TaskCleanupParams, TaskCleanupResult,
    TaskCreate, TaskCreateResult, TaskInfo, TaskListParams, TaskListResult, TaskRef,
    TaskRemoveParams, TaskRemoveResult, TaskRepoParams, TaskResult, TaskShowResult,
    TaskWriteBackParams, TrackerAuth, TrackerCheckParams, TrackerCheckResult, TrackerIssueParams,
    TrackerIssueResult, TrackerSearchParams, TrackerSearchResult,
};

use crate::{Client, Error};

/// The message of `TASKS_UNSUPPORTED` (contracts/rpc.md code 120).
pub const UNSUPPORTED_TEXT: &str =
    "the host's Divider is too old for tasks; reconnect to update it";

/// Whether `e` is `TASKS_UNSUPPORTED`.
pub fn is_unsupported(e: &Error) -> bool {
    matches!(e, Error::Rpc(r) if r.code == code::TASKS_UNSUPPORTED)
}

fn unsupported() -> Error {
    Error::Rpc(RpcError::new(code::TASKS_UNSUPPORTED, UNSUPPORTED_TEXT))
}

impl Client {
    /// The daemon negotiated `tasks`.
    pub fn has_tasks(&self) -> bool {
        self.info().has(capability::TASKS)
    }

    async fn task_call<P: serde::Serialize + Clone, T: serde::de::DeserializeOwned>(
        &self,
        name: &str,
        params: P,
    ) -> Result<T, Error> {
        if !self.has_tasks() {
            return Err(unsupported());
        }
        let link = self.shared.link()?;
        let r = match link.call(name, params.clone()).await {
            Err(Error::Rpc(e)) if e.code == code::HANDOVER => {
                self.shared.next_link(&link).await?.call(name, params).await
            }
            r => r,
        };
        match r {
            Err(Error::Rpc(e)) if e.code == code::METHOD_NOT_FOUND => Err(unsupported()),
            r => r,
        }
    }

    pub async fn tracker_check(&self, auth: TrackerAuth) -> Result<TrackerCheckResult, Error> {
        self.task_call(method::TRACKER_CHECK, TrackerCheckParams { auth })
            .await
    }

    pub async fn tracker_search(
        &self,
        p: TrackerSearchParams,
    ) -> Result<TrackerSearchResult, Error> {
        self.task_call(method::TRACKER_SEARCH, p).await
    }

    pub async fn tracker_issue(&self, p: TrackerIssueParams) -> Result<TrackerIssueResult, Error> {
        self.task_call(method::TRACKER_ISSUE, p).await
    }

    pub async fn task_repo(&self, path: &str, branch: Option<&str>) -> Result<RepoInfo, Error> {
        let p = TaskRepoParams {
            path: path.to_owned(),
            branch: branch.map(str::to_owned),
        };
        self.task_call(method::TASK_REPO, p).await
    }

    /// `task.create`; keys need a daemon with the vault (spec 010 R11).
    pub async fn task_create(&self, p: TaskCreate) -> Result<TaskCreateResult, Error> {
        if !p.grants.is_empty() && !self.info().has(capability::VAULT) {
            return Err(Error::NoVault);
        }
        if !self.has_tasks() {
            return Err(unsupported());
        }
        // Not retried after a handover: the old daemon may have created it.
        let r = self.shared.link()?.call(method::TASK_CREATE, p).await?;
        self.shared.session_created();
        Ok(r)
    }

    pub async fn task_list(&self, git: bool) -> Result<Vec<TaskInfo>, Error> {
        let r: TaskListResult = self
            .task_call(method::TASK_LIST, TaskListParams { git })
            .await?;
        Ok(r.tasks)
    }

    pub async fn task_show(&self, task: &str) -> Result<TaskShowResult, Error> {
        self.task_call(method::TASK_SHOW, task_ref(task)).await
    }

    pub async fn task_finish(&self, task: &str) -> Result<TaskInfo, Error> {
        let r: TaskResult = self.task_call(method::TASK_FINISH, task_ref(task)).await?;
        Ok(r.task)
    }

    pub async fn task_retry(&self, task: &str) -> Result<TaskInfo, Error> {
        let r: TaskResult = self.task_call(method::TASK_RETRY, task_ref(task)).await?;
        Ok(r.task)
    }

    pub async fn task_deliver(&self, task: &str) -> Result<TaskInfo, Error> {
        let r: TaskResult = self.task_call(method::TASK_DELIVER, task_ref(task)).await?;
        Ok(r.task)
    }

    pub async fn task_arm(
        &self,
        auth: TrackerAuth,
        task: Option<&str>,
    ) -> Result<Vec<String>, Error> {
        let p = TaskArmParams {
            auth,
            task: task.map(str::to_owned),
        };
        let r: TaskArmResult = self.task_call(method::TASK_ARM, p).await?;
        Ok(r.armed)
    }

    pub async fn task_write_back(&self, task: &str, enabled: bool) -> Result<TaskInfo, Error> {
        let p = TaskWriteBackParams {
            task: task.to_owned(),
            enabled,
        };
        let r: TaskResult = self.task_call(method::TASK_WRITE_BACK, p).await?;
        Ok(r.task)
    }

    pub async fn task_remove(
        &self,
        task: &str,
        options: RemoveOptions,
    ) -> Result<TaskRemoveResult, Error> {
        let p = TaskRemoveParams {
            task: task.to_owned(),
            options,
        };
        self.task_call(method::TASK_REMOVE, p).await
    }

    pub async fn task_cleanup(&self, dry_run: bool) -> Result<TaskCleanupResult, Error> {
        self.task_call(method::TASK_CLEANUP, TaskCleanupParams { dry_run })
            .await
    }
}

fn task_ref(task: &str) -> TaskRef {
    TaskRef {
        task: task.to_owned(),
    }
}
