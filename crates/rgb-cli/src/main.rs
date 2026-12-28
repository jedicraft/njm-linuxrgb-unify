use clap::{Parser, Subcommand};
use rgb_core::ipc::{DaemonRequest, DaemonResponse, DEFAULT_SOCKET_PATH};
use std::path::PathBuf;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::UnixStream;

#[derive(Parser, Debug)]
#[command(name = "rgb-master", about = "CLI client for rgb-masterd")]
struct Args {
    #[arg(long, default_value = DEFAULT_SOCKET_PATH)]
    socket: PathBuf,
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand, Debug)]
enum Command {
    Status,
    Devices,
    Apply {
        profile: String,
    },
    SetColor {
        device: String,
        color: String,
        #[arg(long)]
        zone: Option<String>,
    },
    ImportLianli {
        #[arg(long)]
        path: Option<String>,
        #[arg(long)]
        save_as: Option<String>,
    },
    ImportOpenrgb {
        #[arg(long)]
        path: Option<String>,
        #[arg(long)]
        save_as: Option<String>,
    },
    Reload,
    Hotplug,
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let args = Args::parse();
    let request = match args.command {
        Command::Status => DaemonRequest::Status,
        Command::Devices => DaemonRequest::Devices,
        Command::Apply { profile } => DaemonRequest::Apply { profile },
        Command::SetColor {
            device,
            color,
            zone,
        } => DaemonRequest::SetColor {
            device,
            color,
            zone,
        },
        Command::ImportLianli { path, save_as } => DaemonRequest::ImportLianLi { path, save_as },
        Command::ImportOpenrgb { path, save_as } => DaemonRequest::ImportOpenRgb { path, save_as },
        Command::Reload => DaemonRequest::Reload,
        Command::Hotplug => DaemonRequest::Hotplug,
    };
    let response = send(&args.socket, &request).await?;
    match response {
        DaemonResponse::Ok { data } => {
            println!("{}", serde_json::to_string_pretty(&data)?);
            Ok(())
        }
        DaemonResponse::Error { message } => {
            eprintln!("error: {message}");
            std::process::exit(1);
        }
    }
}

async fn send(socket: &PathBuf, request: &DaemonRequest) -> anyhow::Result<DaemonResponse> {
    let stream = UnixStream::connect(socket).await?;
    let (reader, mut writer) = stream.into_split();
    let mut encoded = serde_json::to_string(request)?;
    encoded.push('\n');
    writer.write_all(encoded.as_bytes()).await?;
    let mut lines = BufReader::new(reader).lines();
    let line = lines
        .next_line()
        .await?
        .ok_or_else(|| anyhow::anyhow!("daemon closed the connection"))?;
    Ok(serde_json::from_str(&line)?)
}
