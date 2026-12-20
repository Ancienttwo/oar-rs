//! Run with a trusted CLI path and a prompt. This may use your subscription.
use oar::{
    Error, Result,
    local::{Agent, Pool, Prompt, Target},
};
use std::time::Duration;

#[tokio::main]
async fn main() -> Result<()> {
    let mut args = std::env::args().skip(1);
    let (Some(id), Some(executable), Some(text)) = (args.next(), args.next(), args.next()) else {
        eprintln!("Usage: local <agent> <absolute path to CLI> <prompt>");
        for agent in Agent::ALL {
            println!("{} ({})", agent.id(), agent.exe());
        }
        return Ok(());
    };
    let agent = Agent::parse(&id).ok_or(Error::UnknownRuntime(id))?;
    let target = Target::new(agent, executable);
    let pool = Pool::default();
    let prompt = Prompt {
        text: &text,
        instructions: "Answer in plain text.",
        ..Prompt::default()
    };
    let result = pool
        .complete(
            &target,
            prompt,
            Default::default(),
            |_| {},
            |s| print!("{s}"),
        )
        .await;
    let drained = pool.shutdown(Duration::from_secs(4)).await;
    result?;
    println!();
    if !drained {
        return Err(Error::timeout("agent shutdown"));
    }
    Ok(())
}
