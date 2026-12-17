use rmcp::handler::server::wrapper::Parameters;
use rmcp::{tool, tool_router};

use crate::args::RebuildIndexesArgs;
use crate::handler::MemoryHandler;

#[tool_router(router = tool_router_rebuild_indexes, vis = "pub(crate)")]
impl MemoryHandler {
    #[tool(
        name = "rebuild_indexes",
        description = "Rebuild all search indexes from Tracker"
    )]
    async fn rebuild_indexes(
        &self,
        Parameters(args): Parameters<RebuildIndexesArgs>,
    ) -> Result<String, String> {
        super::run_rebuild_indexes_tool(self, "rebuild_indexes", &args).await
    }
}
