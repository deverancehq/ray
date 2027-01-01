//! Short cards of the language, for who has never seen it.
use std::process::ExitCode;

const GUIDE: &str = include_str!("../../../../docs/guide.md");

pub fn run(args: &[String]) -> Result<ExitCode, String> {
    let topics = GUIDE.split("\n## ").skip(1).map(|section| section.split_once('\n').unwrap_or((section, "")));
    match args {
        [] => {
            println!("rayline guide <topic>\n");
            for (name, _) in topics {
                println!("  {name}");
            }
        }
        [wanted] => {
            let Some((name, body)) = topics.clone().find(|(name, _)| name == wanted) else {
                return Err(format!("there is no topic `{wanted}`; `rayline guide` lists them"));
            };
            println!("## {name}\n{}", body.trim_end());
        }
        _ => return Err("usage: rayline guide [topic]".into()),
    }
    Ok(ExitCode::SUCCESS)
}
