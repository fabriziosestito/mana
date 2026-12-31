defmodule Conf.DiskTables do
  @moduledoc "dets, disk_log, and the files of ets."

  def go do
    dir = Path.join(System.tmp_dir!(), "mana_disk_tables_#{System.pid()}")
    File.mkdir_p!(dir)
    dets(dir)
    bags(dir)
    not_closed(dir)
    ets_files(dir)
    logs(dir)
    wrap_logs(dir)
    File.rm_rf!(dir)

    IO.inspect(
      for name <- [:kernel_safe_sup, :dets_sup, :disk_log_sup], do: is_pid(Process.whereis(name))
    )
  end

  defp path(dir, name), do: String.to_charlist(Path.join(dir, name))

  defp dets(dir) do
    file = path(dir, "set.dets")
    IO.inspect(:dets.open_file(:set, file: file, type: :set, auto_save: 1000))
    IO.inspect(:dets.insert(:set, for(i <- 1..2000, do: {i, i * i, "row #{i}"})))
    IO.inspect(:dets.insert_new(:set, {1, :no}))
    IO.inspect(:dets.lookup(:set, 7))
    IO.inspect(:dets.delete(:set, 8))
    IO.inspect(:dets.member(:set, 8))
    IO.inspect(:dets.update_counter(:set, 9, {2, 5}))
    IO.inspect(:dets.sync(:set))
    IO.inspect({:dets.info(:set, :size), :dets.info(:set, :type), :dets.info(:set, :keypos)})
    IO.inspect(:dets.info(:set, :file_size) == File.stat!(file).size)
    IO.inspect(:dets.is_dets_file(file))
    IO.inspect(:dets.match_object(:set, {:_, 100, :_}))
    IO.inspect(Enum.sort(:dets.select(:set, [{{:"$1", :"$2", :_}, [{:<, :"$2", 30}], [:"$1"]}])))
    IO.inspect(:dets.foldl(fn {_, v, _}, sum -> sum + v end, 0, :set))
    IO.inspect(:dets.close(:set))
    IO.inspect(:dets.info(:set))

    {:ok, :set} = :dets.open_file(:set, file: file)
    IO.inspect({:dets.info(:set, :size), :dets.lookup(:set, 9), :dets.lookup(:set, 8)})
    IO.inspect(:dets.select_delete(:set, [{{:"$1", :_, :_}, [{:>, :"$1", 10}], [true]}]))
    IO.inspect(Enum.sort(:dets.match(:set, {:"$1", :"$2", :_})))
    IO.inspect(:dets.delete_all_objects(:set))
    IO.inspect(:dets.first(:set))
    :ok = :dets.close(:set)

    IO.inspect(:dets.open_file(:set, file: file, type: :bag) |> elem(0))
    IO.inspect(:dets.open_file(:none, file: path(dir, "no/such"), access: :read) |> elem(0))
    File.write!(path(dir, "text"), "this is not a table")
    IO.inspect(:dets.open_file(path(dir, "text")) |> elem(0))
  end

  defp bags(dir) do
    for type <- [:bag, :duplicate_bag] do
      {:ok, _} = :dets.open_file(type, file: path(dir, "#{type}"), type: type, ram_file: true)
      :ok = :dets.insert(type, [{:a, 1}, {:a, 1}, {:a, 2}, {:b, 1}])
      IO.inspect(Enum.sort(:dets.lookup(type, :a)))
      :ok = :dets.delete_object(type, {:a, 1})
      IO.inspect(Enum.sort(:dets.lookup(type, :a)))
      IO.inspect({:dets.close(type), File.exists?(path(dir, "#{type}"))})
    end
  end

  # The owner of the table dies, or its server is killed before it saves.
  defp not_closed(dir) do
    file = path(dir, "killed.dets")

    {_, ref} =
      spawn_monitor(fn ->
        {:ok, t} = :dets.open_file(:killed, file: file)
        :ok = :dets.insert(t, {:owner, :died})
      end)

    receive(do: ({:DOWN, ^ref, _, _, reason} -> IO.inspect(reason)))
    {:ok, t} = :dets.open_file(:killed, file: file)
    IO.inspect(:dets.lookup(t, :owner))

    :ok = :dets.insert(t, for(i <- 1..500, do: {i, i}))
    raw_reads(file)
    :ok = :dets.sync(t)
    kill_table(t)
    IO.inspect(:dets.open_file(:synced, file: file, repair: false))

    IO.inspect(
      {:dets.info(:synced, :size), :dets.lookup(:synced, 250), :dets.lookup(:synced, :owner)}
    )

    :ok = :dets.insert(:synced, for(i <- 501..900, do: {i, i}))
    IO.inspect(:dets.lookup(:synced, 900))
    kill_table(:synced)
    # The kernel supervisor logs the repair.
    :logger.set_primary_config(:level, :none)
    copy = path(dir, "copy.dets")
    File.cp!(file, copy)
    IO.inspect(:dets.open_file(:copy, file: copy, repair: false) |> elem(0))
    {:ok, t} = :dets.open_file(:copy, file: copy)
    IO.inspect({:dets.info(t, :size), :dets.lookup(t, 250), :dets.lookup(t, 900)})
    IO.inspect(:dets.close(t))
  end

  defp kill_table(t) do
    server = :dets.info(t, :pid)
    ref = Process.monitor(server)
    Process.exit(server, :kill)
    receive(do: ({:DOWN, ^ref, _, _, reason} -> IO.inspect(reason)))
  end

  defp raw_reads(file) do
    path = file ++ ~c".raw"
    File.write!(path, [<<4::32, 20::32>>, <<0::32, 20::32>>, <<9::32, 90::32>>, "data"])
    {:ok, f} = :file.open(path, [:raw, :read, :binary])

    for {at, max} <- [{0, 100}, {0, 3}, {8, 100}, {16, 100}, {25, 100}, {100, 100}],
        do: IO.inspect(:file.ipread_s32bu_p32bu(f, at, max))

    :ok = :file.close(f)
  end

  defp ets_files(dir) do
    file = path(dir, "ets")
    tab = :ets.new(:saved, [:ordered_set, :protected, keypos: 2])
    :ets.insert(tab, for(i <- 1..300, do: {:row, i, %{n: i}, [1.5, "x"]}))
    IO.inspect(:ets.tab2file(tab, file, extended_info: [:md5sum, :object_count]))
    {:ok, info} = :ets.tabfile_info(file)

    IO.inspect(
      Keyword.take(info, [:name, :type, :protection, :named_table, :keypos, :size, :extended_info])
    )

    IO.inspect(:ets.delete(tab))
    {:ok, back} = :ets.file2tab(file, verify: true)
    IO.inspect({:ets.info(back, :size), :ets.info(back, :type), :ets.lookup(back, 300)})
    IO.inspect(:ets.file2tab(path(dir, "nothing")) |> elem(0))
    size = File.stat!(file).size
    File.write!(file, binary_part(File.read!(file), 0, size - 40))
    IO.inspect(:ets.file2tab(file, verify: true) |> elem(0))

    {:ok, t} = :dets.open_file(:from_ets, file: path(dir, "from_ets"), keypos: 2)
    IO.inspect(:dets.from_ets(t, back))
    copy = :ets.new(:copy, keypos: 2)
    IO.inspect({:dets.to_ets(t, copy) == copy, :ets.info(copy, :size)})
    :ok = :dets.close(t)
  end

  defp logs(dir) do
    # The process is linked to the logs that it kills.
    Process.flag(:trap_exit, true)
    file = path(dir, "halt.log")
    IO.inspect(:disk_log.open(name: :halt, file: file))
    IO.inspect(:disk_log.log(:halt, {:first, 1}))
    IO.inspect(:disk_log.log_terms(:halt, [:a, "b", ~c"c"]))
    IO.inspect(:disk_log.alog(:halt, :async))
    IO.inspect(:disk_log.sync(:halt))
    IO.inspect(terms(:halt, :start, []))

    IO.inspect(
      Keyword.take(:disk_log.info(:halt), [:name, :type, :format, :items, :mode, :status])
    )

    IO.inspect(:disk_log.close(:halt))
    IO.inspect(:disk_log.log(:halt, :closed))

    {:ok, :halt} = :disk_log.open(name: :halt, file: file)
    IO.inspect({:disk_log.log(:halt, :more), length(terms(:halt, :start, []))})
    server = :disk_log.pid2name(self())
    IO.inspect(server)
    [log] = for {pid, _} <- [hd(:disk_log.info(:halt)[:owners])], do: pid
    IO.inspect(log == self())
    # A log that was not closed.
    [{:disk_log_sup, sup, _, _}] =
      for(
        {:disk_log_sup, _, _, _} = child <- Supervisor.which_children(:kernel_safe_sup),
        do: child
      )

    for {_, pid, _, _} <- Supervisor.which_children(sup) do
      ref = Process.monitor(pid)
      Process.exit(pid, :kill)
      receive(do: ({:DOWN, ^ref, _, _, reason} -> IO.inspect(reason)))
    end

    IO.inspect(
      match?(
        {:error, {:need_repair, ^file}},
        :disk_log.open(name: :halt, file: file, repair: false)
      )
    )

    {:repaired, :halt, recovered, bad} = :disk_log.open(name: :halt, file: file, quiet: true)
    IO.inspect({recovered, bad})
    IO.inspect({:disk_log.truncate(:halt), :disk_log.log(:halt, :new), terms(:halt, :start, [])})
    :ok = :disk_log.close(:halt)

    text = path(dir, "text.log")
    {:ok, :text} = :disk_log.open(name: :text, file: text, format: :external)
    IO.inspect({:disk_log.blog(:text, "line 1\n"), :disk_log.blog_terms(:text, ["2\n", "3\n"])})
    IO.inspect({:disk_log.close(:text), File.read!(text)})
  end

  defp wrap_logs(dir) do
    file = path(dir, "wrap")
    options = [name: :wrap, file: file, type: :wrap, size: {400, 3}, notify: true]
    IO.inspect(:disk_log.open(options))
    for i <- 1..60, do: :ok = :disk_log.log(:wrap, {:item, i, "0123456789"})
    IO.inspect(notifications([]))
    kept = terms(:wrap, :start, [])
    IO.inspect({length(kept), hd(kept), List.last(kept)})
    info = :disk_log.info(:wrap)

    IO.inspect(
      Keyword.take(info, [:size, :current_file, :no_overflows, :no_items, :no_written_items])
    )

    IO.inspect(:disk_log.next_file(:wrap))
    IO.inspect(:disk_log.change_size(:wrap, {800, 2}))
    IO.inspect(:disk_log.close(:wrap))
    IO.inspect(Enum.sort(File.ls!(dir)) |> Enum.filter(&String.starts_with?(&1, "wrap")))
    {:ok, :wrap} = :disk_log.open(name: :wrap, file: file, type: :wrap)
    IO.inspect({:disk_log.log(:wrap, :again), List.last(terms(:wrap, :start, []))})
    IO.inspect(:disk_log.close(:wrap))
  end

  defp notifications(acc) do
    receive do
      {:disk_log, _, :wrap, what} -> notifications([what | acc])
    after
      0 -> Enum.reverse(acc)
    end
  end

  defp terms(log, cont, acc) do
    case :disk_log.chunk(log, cont) do
      :eof -> acc
      {cont, terms} -> terms(log, cont, acc ++ terms)
      {cont, terms, _bad} -> terms(log, cont, acc ++ terms)
    end
  end
end
