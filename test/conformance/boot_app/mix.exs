defmodule BootApp.MixProject do
  use Mix.Project

  def project do
    [
      app: :boot_app,
      version: "0.1.0",
      elixirc_options: [debug_info: true],
      # As in an application of an umbrella.
      config_path: "umbrella/config/config.exs",
      deps: [
        {:mana, path: "../../../hex/mana"},
        {:boot_dep, path: "dep"}
      ]
    ]
  end

  def application do
    [
      mod: {BootApp, [:arg]},
      extra_applications: [:logger, :eex],
      included_applications: [],
      start_phases: [first: [1], second: []],
      env: [from_file: 1, from_config: 1, from_runtime: 1]
    ]
  end
end
