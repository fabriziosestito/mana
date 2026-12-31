defmodule ManaJSON.MixProject do
  use Mix.Project

  @version "0.1.0"

  def project do
    [
      app: :mana_json,
      version: @version,
      elixir: "~> 1.15",
      deps: deps(),
      mana_native: [
        packages: [
          {:mana_json, [module: "mana_json_native"]}
        ]
      ],
      description:
        "Native JSON for apps compiled with mana. encode/decode are a " <>
          "native BIF backed by serde_json; on BEAM the module is a stub and " <>
          "the host app uses Jason directly (config_env() switch)."
    ]
  end

  def application do
    [extra_applications: [:logger]]
  end

  defp deps do
    []
  end
end
