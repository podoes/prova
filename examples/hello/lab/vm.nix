{ pkgs, args }:
{
  nodes.web = { ... }: {
    services.nginx = {
      enable = true;
      virtualHosts."_".locations."/" = {
        return = "200 'hello from prova'";
        extraConfig = "default_type text/plain;";
      };
    };
  };
}
