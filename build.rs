fn main() {
    // 1.4: the full screen fits without scrolling, and the widgets' touch targets come out at 56-78 pixels on the unit's 768x1024 screen
    slint_build::compile_with_config("ui/main.slint", slint_build::CompilerConfiguration::new()
        .with_style("material".into())
        .with_scale_factor(1.4)
        .embed_resources(slint_build::EmbedResourcesKind::EmbedForSoftwareRenderer)).unwrap();
}
