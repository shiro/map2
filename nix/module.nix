{
  config,
  lib,
  pkgs,
  ...
}:

let
  cfg = config.services.map2;
in
{
  options.services.map2 = {
    enable = lib.mkEnableOption "access to input devices and uinput for map2 scripts";

    users = lib.mkOption {
      type = lib.types.listOf lib.types.str;
      default = [ ];
      example = [ "alice" ];
      description = ''
        Users who can run map2 scripts. They are added to the `input` and `uinput` groups, so every
        program they run can read all input devices, including what is typed on the keyboard.
      '';
    };

    python = lib.mkOption {
      type = lib.types.package;
      default = pkgs.python3.withPackages (ps: [ ps.map2 ]);
      defaultText = lib.literalExpression "pkgs.python3.withPackages (ps: [ ps.map2 ])";
      description = "The Python that runs the scripts. Override it to add more Python packages.";
    };

    scripts = lib.mkOption {
      type = lib.types.attrsOf lib.types.path;
      default = { };
      example = lib.literalExpression "{ remap = ./remap.py; }";
      description = ''
        Scripts to start when one of the `users` logs in to a graphical session. Each one is a systemd
        user service named `map2-<name>`.
      '';
    };
  };

  config = lib.mkIf cfg.enable {
    hardware.uinput.enable = true;
    users.groups.input.members = cfg.users;
    users.groups.uinput.members = cfg.users;

    systemd.user.services = lib.mapAttrs' (
      name: script:
      lib.nameValuePair "map2-${name}" {
        description = "map2 script ${name}";
        partOf = [ "graphical-session.target" ];
        after = [ "graphical-session.target" ];
        wantedBy = [ "graphical-session.target" ];
        unitConfig.ConditionGroup = "uinput";
        serviceConfig = {
          ExecStart = "${cfg.python}/bin/python -u ${script}";
          Restart = "on-failure";
          RestartSec = 2;
        };
      }
    ) cfg.scripts;
  };
}
