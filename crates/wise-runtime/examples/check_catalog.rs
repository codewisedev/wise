//! Prints the models and skills Wise finds for each agent CLI on this computer.
use wise_domain::Provider;
use wise_runtime::catalog;

fn main() {
    for provider in [Provider::Codex, Provider::Claude] {
        let models = catalog::models(provider);
        let skills = catalog::skills(provider);
        println!(
            "{provider}: {} models, {} skills",
            models.len(),
            skills.len()
        );
        println!(
            "  models: {:?}",
            models.iter().map(|m| &m.id).collect::<Vec<_>>()
        );
        println!(
            "  first skills: {:?}",
            skills.iter().take(6).map(|s| &s.name).collect::<Vec<_>>()
        );
    }
}
