// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! `rezzer skill`: prints the skill the MCP server serves, for agents that use the command
//! line without MCP.

use std::process::ExitCode;

/// Prints the skill text as it is, with its frontmatter. Reads no config.
pub(crate) fn run() -> Result<ExitCode, String> {
    crate::print(rezzer_mcp::skill::SKILL_MD)?;
    Ok(ExitCode::SUCCESS)
}
