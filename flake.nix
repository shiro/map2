{
  description = "Linux input remapping library for Python";

  inputs.nixpkgs.url = "github:NixOS/nixpkgs/nixos-unstable";

  outputs =
    { self, nixpkgs }:
    let
      systems = [
        "x86_64-linux"
        "aarch64-linux"
      ];
      forAllSystems =
        f:
        nixpkgs.lib.genAttrs systems (
          system: f (nixpkgs.legacyPackages.${system}.extend self.overlays.default)
        );
    in
    {
      # adds map2 to the packages of every Python version: python3.withPackages (ps: [ ps.map2 ])
      overlays.default = final: prev: {
        pythonPackagesExtensions = prev.pythonPackagesExtensions ++ [
          (pyfinal: pyprev: {
            # python3Packages.libevdev is something else, the Python bindings
            map2 = pyfinal.callPackage ./nix/package.nix { inherit (final) libevdev; };
          })
        ];
      };

      packages = forAllSystems (pkgs: {
        # a Python that has map2: nix shell github:shiro/map2 -c python script.py
        default = pkgs.python3.withPackages (ps: [ ps.map2 ]);
        # the library alone
        map2 = pkgs.python3Packages.map2;
      });

      # nix run github:shiro/map2 -- devices
      apps = forAllSystems (pkgs: {
        default = {
          type = "app";
          program = "${pkgs.writeShellScript "map2" ''
            exec ${pkgs.python3.withPackages (ps: [ ps.map2 ])}/bin/python -m map2 "$@"
          ''}";
          meta.description = "List input devices and show their events";
        };
      });

      nixosModules.default = {
        imports = [ ./nix/module.nix ];
        nixpkgs.overlays = [ self.overlays.default ];
      };

      checks = forAllSystems (pkgs: {
        inherit (pkgs.python3Packages) map2;
        module = pkgs.testers.runNixOSTest (import ./nix/test.nix self.nixosModules.default);
      });

      formatter = forAllSystems (pkgs: pkgs.nixfmt);
    };
}
