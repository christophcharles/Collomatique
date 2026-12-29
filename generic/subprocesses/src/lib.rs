mod process;
mod worker;

pub use collomatique_rpc::RpcDecodeError;
pub use process::{
    KillError, OutputData, Process, ProcessEvent, SendError, SpawnError, StdStream, StdinWriter,
};
pub use worker::{EngineExe, RpcWriter, Worker, WorkerError, WorkerEvent, WorkerSpawnError};
