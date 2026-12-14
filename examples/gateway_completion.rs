//! Example: Chat completion via the Otari gateway.
//!
//! # Setup
//!
//! Hosted (otari.ai), with an API key from your workspace's API keys page.
//! `OTARI_API_BASE` overrides the hosted origin and receives the key, so set
//! it first:
//! ```sh
//! unset OTARI_API_BASE                          # United States
//! # export OTARI_API_BASE=https://eu.api.otari.ai  # European Union instead
//! export OTARI_AI_TOKEN=otk_...
//! export OTARI_MODEL=...   # a selector copied from the Models page
//! ```
//!
//! Self-hosted gateway:
//! ```sh
//! unset OTARI_AI_TOKEN   # it takes precedence over OTARI_API_KEY
//! export OTARI_API_BASE=http://localhost:8000
//! export OTARI_API_KEY=...
//! export OTARI_MODEL=openai:gpt-4o-mini
//! ```
//!
//! # Run
//!
//! ```sh
//! cargo run --example gateway_completion
//! ```

use futures::StreamExt;
use otari::{completion, completion_stream, ChunkAccumulator, CompletionOptions, Message};

#[tokio::main]
async fn main() -> otari::Result<()> {
    let model = std::env::var("OTARI_MODEL").unwrap_or_else(|_| "openai:gpt-4o-mini".to_string());
    let messages = vec![Message::user("Say hello in three languages.")];
    let options = CompletionOptions::default();

    // --- Non-streaming ---
    println!("--- Non-streaming ---");
    let response = completion(&model, messages.clone(), options.clone()).await?;
    println!("{}", response.content().unwrap_or("(no content)"));

    if let Some(usage) = &response.usage {
        println!(
            "Tokens: {} prompt + {} completion = {} total",
            usage.prompt_tokens, usage.completion_tokens, usage.total_tokens
        );
    }

    // --- Streaming ---
    println!("\n--- Streaming ---");
    let mut stream = completion_stream(&model, messages, options).await?;

    let mut acc = ChunkAccumulator::new();
    while let Some(chunk) = stream.next().await {
        let chunk = chunk?;
        if let Some(content) = chunk.content() {
            print!("{content}");
        }
        acc.add(&chunk);
    }
    println!();

    if let Some(usage) = &acc.usage {
        println!(
            "Tokens: {} prompt + {} completion = {} total",
            usage.prompt_tokens, usage.completion_tokens, usage.total_tokens
        );
    }

    Ok(())
}
