{
  pkgs,
  inputs,
  ...
}:

let
  # TODO(Timon): Remove this once rust 1.100 is available in nixpkgs
  toolchain = pkgs.rust-bin.fromRustupToolchain {
    channel = "1.100";
    profile = "minimal";
    components = [
      "clippy"
      "rustfmt"
      "rust-src"
      "rust-analyzer"
    ];
    targets = [ "wasm32-unknown-unknown" ];
  };
in
{
  lib = (inputs.crane.mkLib pkgs).overrideToolchain toolchain // {
    vendorCargoDepsFlatten =
      src:
      pkgs.stdenvNoCC.mkDerivation (finalAttrs: {
        name = "graphite-cargo-vendored";
        inherit src;

        installPhase = ''
          cp -rL --no-preserve=mode "$src" "$out"
          chmod -R u+w "$out"
          find "$out" -type f -print0 | xargs -r -0 sed -i "s|$src|$out|g"
        '';

        disallowedReferences = [ finalAttrs.src ];

        dontUnpack = true;
        dontConfigure = true;
        dontBuild = true;
      });
  };
}
