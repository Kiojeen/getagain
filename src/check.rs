//! Asks the original address whether it still has exactly this file. No cookies, no login.
use std::{fs::File, io::{Read, Seek, SeekFrom}, path::Path, time::Duration};
use ureq::{Agent, http::{Response, header}};

#[derive(Debug, PartialEq, Clone)]
pub enum Answer {
    /// Same size, and the start, middle and end are the same bytes.
    Same,
    /// Something is there, but it could not be proven to be the same.
    Unproven(&'static str),
    Gone(String),
}
const PIECE: u64 = 64 * 1024;
/// Up to this size the three pieces cover every byte.
pub const COVERED: u64 = 3 * PIECE;

pub fn agent() -> Agent {
    Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(30)))
        .http_status_as_error(false)
        .user_agent(concat!("getagain/", env!("CARGO_PKG_VERSION")))
        .build()
        .into()
}

pub fn ask(agent: &Agent, url: &str, file: &Path) -> Answer {
    try_ask(agent, url, file).unwrap_or_else(|e| Answer::Gone(e.to_string()))
}
fn try_ask(agent: &Agent, url: &str, file: &Path) -> anyhow::Result<Answer> {
    let mut f = File::open(file)?;
    let size = f.metadata()?.len();
    if size == 0 {
        return Ok(Answer::Unproven("the file is empty"));
    }
    let mut starts = vec![0, (size / 2).saturating_sub(PIECE / 2), size.saturating_sub(PIECE)];
    starts.dedup();
    for from in starts {
        let to = (from + PIECE).min(size) - 1;
        let mut answer = agent.get(url).header("Range", format!("bytes={from}-{to}")).header("Accept-Encoding", "identity").call()?;
        let whole = match answer.status().as_u16() {
            206 => false,
            200 if from == 0 => true,
            200 => return Ok(Answer::Unproven("the site changes its answers")),
            416 => return Ok(Answer::Unproven("the size is different now")),
            code => return Ok(Answer::Gone(format!("the site answers {code}"))),
        };
        if answer.headers().get(header::CONTENT_ENCODING).is_some_and(|e| e != "identity") {
            return Ok(Answer::Unproven("the site sends it packed"));
        }
        let expected = if whole { text(&answer, header::CONTENT_LENGTH) == Some(size.to_string()) } else { text(&answer, header::CONTENT_RANGE) == Some(format!("bytes {from}-{to}/{size}")) };
        if !expected {
            return Ok(Answer::Unproven("the size is different now"));
        }
        let mut mine = vec![0; (to - from + 1) as usize];
        f.seek(SeekFrom::Start(from))?;
        f.read_exact(&mut mine)?;
        let mut theirs = vec![0; mine.len()];
        answer.body_mut().as_reader().read_exact(&mut theirs)?;
        if mine != theirs {
            return Ok(Answer::Unproven("the content is different now"));
        }
        if whole {
            // The site ignored the request for a piece. Reading on would download everything.
            return Ok(if size <= PIECE { Answer::Same } else { Answer::Unproven("same size and start, but the site does not send pieces to compare the rest") });
        }
    }
    Ok(Answer::Same)
}
fn text<T>(r: &Response<T>, name: header::HeaderName) -> Option<String> {
    Some(r.headers().get(name)?.to_str().ok()?.trim().to_owned())
}
