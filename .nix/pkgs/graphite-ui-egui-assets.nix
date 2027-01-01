{ info, pkgs, ... }:

let
  lockContent = builtins.readFile "${info.src}/desktop/ui-egui/.assets";
  lines = builtins.filter (s: s != [ ] && s != "") (builtins.split "\n" lockContent);
  archives = builtins.genList (
    i:
    pkgs.fetchurl {
      url = builtins.elemAt lines (2 * i);
      sha256 = builtins.elemAt lines (2 * i + 1);
    }
  ) (builtins.length lines / 2);
in
pkgs.runCommand "${info.pname}-ui-egui-assets" { } ''
  mkdir -p $out
  ${pkgs.lib.concatMapStrings (archive: ''
    tar -xvf ${archive} -C $out --strip-components 1
  '') archives}
''
