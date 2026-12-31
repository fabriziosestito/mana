%% The Erlang part of Conf.FunInfo.
-module(conf_funs).
-export([funs/2, named/2]).

funs(A, B) ->
    InList = [fun() -> {X, A} end || X <- [1, 2]],
    Sum = fun(P) -> [Q + P || Q <- B] end,
    Tail = fun(Zed, _Unused) -> {Zed, Sum, B, A} end,
    [fun local/1, fun lists:map/2, Sum, Tail | InList].

%% What fun_info tells of a named fun.
named(A, B) ->
    Named = fun Loop(0) -> {A, B}; Loop(N) -> Loop(N - 1) end,
    {Named(3), [erlang:fun_info(Named, Item) || Item <- [module, arity, type, uniq]]}.

local(X) -> X.
