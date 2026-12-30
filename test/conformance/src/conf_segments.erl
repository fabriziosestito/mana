%% Elixir rejects these sizes at compile time.
-module(conf_segments).
-export([floats/2]).

floats(Bin, X) ->
    [case Bin of <<F:0/float, _/binary>> -> F; _ -> none end,
     case Bin of <<F:8/float, _/binary>> -> F; _ -> none end,
     case Bin of <<F:17/float, _/binary>> -> F; _ -> none end,
     attempt(fun() -> <<X:0/float>> end),
     attempt(fun() -> <<X:8/float>> end),
     attempt(fun() -> <<X:17/float>> end),
     attempt(fun() -> <<16#D800/utf8>> end),
     attempt(fun() -> <<16#D800/utf16>> end)].

attempt(Fun) ->
    try Fun() catch Class:Reason -> {Class, Reason} end.
