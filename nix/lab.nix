# Built by `prova run` for nixos labs. Reads config.json next to it.
let
  cfg = builtins.fromJSON (builtins.readFile ./config.json);
  pkgs = import (fetchTarball { inherit (cfg.nixpkgs) url sha256; }) { };
  lib = pkgs.lib;
  keys = import "${pkgs.path}/nixos/tests/ssh-keys.nix" pkgs;

  store = name: path: builtins.path { inherit path; name = "prova-" + builtins.replaceStrings [ "/" ] [ "-" ] name; };
  args = builtins.mapAttrs store cfg.nix_args;
  project = import cfg.nodes_file { inherit pkgs args; };
  nodeNames = builtins.attrNames project.nodes;

  view = pkgs.runCommand "prova-view" { } ''
    mkdir -p $out
    ${lib.concatStringsSep "\n" (
      lib.mapAttrsToList (dest: src: ''
        mkdir -p "$(dirname "$out/${dest}")"
        cp -rL ${store dest src} "$out/${dest}"
      '') cfg.files
    )}
  '';

  provaBin = pkgs.runCommand "prova-bin" { } ''
    mkdir -p $out/bin
    cp ${builtins.path { path = cfg.prova_bin; name = "prova-binary"; }} $out/bin/prova
    chmod +x $out/bin/prova
  '';

  test = pkgs.testers.runNixOSTest {
    name = "prova-${cfg.lab}";
    defaults = {
      services.openssh.enable = true;
      users.users.root.openssh.authorizedKeys.keys = [ keys.snakeOilPublicKey ];
      networking.firewall.enable = false;
    };
    nodes = project.nodes // {
      prova = { nodes, ... }: {
        imports = [ (project.driver or { }) ];
        virtualisation.memorySize = cfg.driver_memory_mb;
        environment.systemPackages =
          [ provaBin pkgs.openssh pkgs.bash pkgs.coreutils ] ++ map (n: pkgs.${n}) cfg.packages;
        environment.etc."prova/nodes.json".text = builtins.toJSON {
          ssh_opts = [
            "-i" "/etc/prova/key"
            "-o" "BatchMode=yes"
            "-o" "StrictHostKeyChecking=no"
            "-o" "UserKnownHostsFile=/dev/null"
          ];
          nodes = lib.genAttrs nodeNames (n: {
            user = "root";
            host = n;
            ssh_port = 22;
            ip = nodes.${n}.networking.primaryIPAddress;
            ports = { };
          });
        };
        environment.etc."prova/key" = {
          source = keys.snakeOilPrivateKey;
          mode = "0600";
        };
        environment.etc."prova/view".source = view;
      };
    };
    testScript = builtins.readFile ./driver.py;
  };
in
assert lib.assertMsg (!(project.nodes ? prova)) "lab ${cfg.lab}: node name prova is reserved";
{
  driver = test.driver;
  driverInteractive = test.driverInteractive;
}
