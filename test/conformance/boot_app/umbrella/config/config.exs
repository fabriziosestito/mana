import Config

# The time stamps of the reports differ.
config :logger, level: :none

config :boot_app, from_config: 2, from_runtime: 2
config :boot_dep, greeting: "configured"

# `from_file` is equal to the value of the .app file.
config :boot_app, BootApp.Settings, from_file: 1, deep: [a: 1, b: [c: 2]], list: [1, 2]
config :boot_app, BootApp.Settings, deep: [b: [d: 3]], upcase: &String.upcase/1
config :boot_app, BootApp.Settings, regex: ~r/ab+/iE, module: BootApp.Settings.Named
config :boot_app, same: [x: 1]
# No application has these names.
config :boot_settings, deep: [a: [b: 1]], env: config_env()
config :boot_ghost, haunted: true
config :iex, history_size: 7

import_config "imported.exs"
