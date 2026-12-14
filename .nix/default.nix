inputs:

let
  systems = [
    "x86_64-linux"
    "aarch64-linux"
  ];
  forAllSystems = f: inputs.nixpkgs.lib.genAttrs systems (system: f system);
  args =
    system:
    (
      let
        lib = inputs.nixpkgs.lib // {
          call = p: import p args;
        };

        pkgs = import inputs.nixpkgs {
          inherit system;
          overlays = [ (import inputs.rust-overlay) ];
        };

        info = {
          pname = "graphite";
          version = "unstable";
          src = inputs.nixpkgs.lib.cleanSourceWith {
            src = ./..;
            filter = path: type: !(type == "directory" && builtins.baseNameOf path == ".nix");
          };
          cargoVendored = deps.crane.lib.vendorCargoDeps { inherit (info) src; };
        };

        deps = {
          crane = lib.call ./deps/crane.nix;
          cargoAbout = lib.call ./deps/cargo-about.nix;
        };

        args = {
          inherit system;
          inherit (inputs) self;
          inherit inputs;
          inherit pkgs;
          inherit lib;
          inherit info;
          inherit deps;
        }
        // inputs;
      in
      args
    );
  withArgs = f: forAllSystems (system: f (args system));
in
{
  packages = withArgs (
    { lib, ... }:
    rec {
      default = graphite;
      graphite = (lib.call ./pkgs/graphite.nix) { };
      graphite-dev = (lib.call ./pkgs/graphite.nix) { dev = true; };
      graphite-branding = lib.call ./pkgs/graphite-branding.nix;
      graphite-bundle = (lib.call ./pkgs/graphite-bundle.nix) { };
      graphite-bundle-dev = (lib.call ./pkgs/graphite-bundle.nix) { graphite = graphite-dev; };
      graphite-flatpak-manifest = (lib.call ./pkgs/graphite-flatpak-manifest.nix) { };
      graphite-flatpak-manifest-dev = (lib.call ./pkgs/graphite-flatpak-manifest.nix) {
        graphite-bundle = graphite-bundle-dev;
      };
      graphite-cef = lib.call ./pkgs/graphite-cef.nix;

      graphite-ui-next = (lib.call ./pkgs/graphite-ui-next.nix) { };
      graphite-dev-ui-next = (lib.call ./pkgs/graphite-ui-next.nix) { dev = true; };
      graphite-ui-next-assets = lib.call ./pkgs/graphite-ui-next-assets.nix;
      graphite-bundle-ui-next = (lib.call ./pkgs/graphite-bundle.nix) {
        graphite = graphite-ui-next;
        cef = null;
      };
      graphite-bundle-dev-ui-next = (lib.call ./pkgs/graphite-bundle.nix) {
        graphite = graphite-dev-ui-next;
        cef = null;
      };
      graphite-flatpak-manifest-ui-next = (lib.call ./pkgs/graphite-flatpak-manifest.nix) {
        graphite-bundle = graphite-bundle-ui-next;
      };
      graphite-flatpak-manifest-dev-ui-next = (lib.call ./pkgs/graphite-flatpak-manifest.nix) {
        graphite-bundle = graphite-bundle-dev-ui-next;
      };

      # TODO: graphene-cli = lib.call ./pkgs/graphene-cli.nix;
    }
  );

  devShells = withArgs (
    { lib, ... }:
    let
      shell = lib.makeOverridable (lib.call ./dev.nix);
    in
    {
      default = shell {
        desktop = true;
      };
      full = shell {
        desktop = true;
        x11 = true;
        playwright = true;
      };
      minimal = shell { };
      x11 = shell {
        desktop = true;
        x11 = true;
      };
      playwright = shell {
        playwright = true;
      };
    }
  );

  formatter = withArgs ({ pkgs, ... }: pkgs.nixfmt-tree);
}
