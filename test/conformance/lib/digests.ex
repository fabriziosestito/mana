defmodule Conf.Digests do
  @moduledoc """
  The hash and MAC algorithms of :crypto, their streams and their errors. The
  OpenSSL of some BEAM builds lacks md4, so a unit test of mana-rt covers it.
  """

  @hashes [:md5, :ripemd160, :sha, :sha224, :sha256, :sha384, :sha512, :sha512_224, :sha512_256] ++
            [:sha3_224, :sha3_256, :sha3_384, :sha3_512, :blake2b, :blake2s, :sm3]

  def go do
    long = String.duplicate("0123456789", 100)

    for alg <- @hashes do
      for data <- ["", "abc", ["a", [?b | "c"]], long], do: hex(alg, :crypto.hash(alg, data))
      state = :crypto.hash_init(alg) |> :crypto.hash_update("a") |> :crypto.hash_update(["b", ?c])
      show(:crypto.hash_final(state) == :crypto.hash(alg, "abc"))
      # An update leaves the old state as it is.
      one = :crypto.hash_update(state, long)
      two = :crypto.hash_update(state, "x")
      show(:crypto.hash_final(one) == :crypto.hash(alg, "abc" <> long))
      show(:crypto.hash_final(two) == :crypto.hash(alg, "abcx"))
      info = :crypto.hash_info(alg)
      show({alg, info.size, info.block_size})
    end

    for alg <- [:shake128, :shake256], bits <- [8, 256, 1000 * 8] do
      hex(alg, :crypto.hash_xof(alg, "abc", bits))
    end

    macs()
    show(:crypto.hash_equals("abc", "abc"))
    show(:crypto.hash_equals("abc", "abd"))
    hex(:pbkdf2, :crypto.pbkdf2_hmac(:sha256, "password", "salt", 10, 40))
    hex(:pbkdf2, :crypto.pbkdf2_hmac(:sha512, "password", "salt", 2, 64))
    errors()
  end

  defp macs do
    for alg <- [:md5, :sha, :sha224, :sha256, :sha384, :sha512, :sha3_256, :sha3_512, :blake2b, :blake2s] do
      for key <- ["", "key", String.duplicate("k", 200)] do
        hex(alg, :crypto.mac(:hmac, alg, key, ["da", "ta"]))
      end

      hex(alg, :crypto.macN(:hmac, alg, "key", "data", 7))
      state = :crypto.mac_init(:hmac, alg, "key") |> :crypto.mac_update("da") |> :crypto.mac_update("ta")
      show(:crypto.mac_final(state) == :crypto.mac(:hmac, alg, "key", "data"))
      state = :crypto.mac_init(:hmac, alg, "key") |> :crypto.mac_update("data")
      show(:crypto.mac_finalN(state, 5) == :crypto.macN(:hmac, alg, "key", "data", 5))
    end
  end

  defp errors do
    for f <- [
          fn -> :crypto.hash(id(:sha3), "a") end,
          fn -> :crypto.hash(id(:zork), "a") end,
          fn -> :crypto.hash(id("sha"), "a") end,
          fn -> :crypto.hash(:sha256, id(:a)) end,
          fn -> :crypto.hash_init(id(:zork)) end,
          fn -> :crypto.mac(:hmac, id(:zork), "k", "d") end,
          fn -> :crypto.mac(:hmac, :sha256, id(:k), "d") end,
          fn -> :crypto.mac(id(:zork), :sha256, "k", "d") end
        ],
        do: show(catching(f))
  end

  defp catching(f) do
    f.()
  catch
    :error, reason -> if is_tuple(reason), do: elem(reason, 0), else: reason
  end

  defp hex(alg, bin), do: IO.puts("#{alg} #{Base.encode16(bin)}")
  # Keeps the value unknown to the compiler.
  defp id(x), do: :erlang.binary_to_term(:erlang.term_to_binary(x))
  defp show(x), do: IO.inspect(x)
end
