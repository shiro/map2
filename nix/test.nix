# Boots a VM with the NixOS module and checks that a script of a regular user remaps a (virtual) keyboard.
module: {
  name = "map2";
  # the module adds its own overlay
  node.pkgsReadOnly = false;

  nodes.machine =
    { pkgs, ... }:
    {
      imports = [ module ];
      users.users.alice = {
        isNormalUser = true;
        linger = true;
      };
      services.map2 = {
        enable = true;
        users = [ "alice" ];
        scripts.remap = pkgs.writeText "remap.py" ''
          import map2

          reader = map2.Reader(filter={"name": "Test Keyboard"})
          mapper = map2.Mapper()
          writer = map2.Writer(device_name="Remapped", capabilities={"keys": True})
          map2.link([reader, mapper, writer])
          mapper.map("a", "b")
          reader.on_connect(lambda device: print("connected", flush=True))
          map2.wait()
        '';
      };
      environment.systemPackages = [ pkgs.evtest ];
      environment.etc."type.py".text = ''
        import time

        import map2

        writer = map2.Writer(device_name="Test Keyboard", capabilities={"keys": True})
        while True:
            time.sleep(1)
            writer.send("a")
      '';
    };

  testScript =
    { nodes, ... }:
    ''
      python = "${nodes.machine.services.map2.python}/bin/python"
      user = "systemctl --user -M alice@"

      machine.wait_for_unit("multi-user.target")
      machine.wait_for_unit("user@1000.service")
      # there is no desktop in the VM that would start graphical-session.target
      machine.succeed(f"{user} start map2-remap.service")
      machine.succeed(f"systemd-run -u type {python} /etc/type.py")
      machine.wait_until_succeeds("journalctl _UID=1000 | grep connected", timeout=60)
      device = machine.succeed("grep -l Remapped /sys/class/input/event*/device/name").split("/")[4]
      machine.succeed(f"timeout 10 evtest /dev/input/{device} > /tmp/events || true")
      machine.succeed("grep 'KEY_B), value 1' /tmp/events")
      machine.fail("grep 'KEY_A), value' /tmp/events")
      machine.succeed(f"{user} stop map2-remap.service")
      machine.fail("grep Remapped /sys/class/input/event*/device/name")
    '';
}
