%% The Erlang part of Conf.Erl.
-module(conf_erl).
-export([booleans/0, map_generators/0, comprehensions/0, zip_generators/0, value_lists/0]).
-export([invalid_raises/0, invalid_tests/0, shifts/0, map_arguments/0]).

%% 'not', 'and', 'or', and 'xor' take only booleans. In a guard, another operand
%% makes the clause fail.
booleans() ->
    Terms = [true, false, nil, 1, []],
    lists:foreach(fun(X) ->
        show({X, 'not', catcher(fun() -> not X end), guard_not(X)}),
        lists:foreach(fun(Y) ->
            show({X, Y,
                  catcher(fun() -> X and Y end), guard_and(X, Y),
                  catcher(fun() -> X or Y end), guard_or(X, Y),
                  catcher(fun() -> X xor Y end), guard_xor(X, Y),
                  guard_mixed(X, Y)})
        end, Terms)
    end, Terms),
    show(catcher(fun() -> (hd(Terms) =:= true) and not is_atom(1) end)),
    show(catcher(fun() -> apply(erlang, 'not', [nil]) end)).

guard_not(X) when not X -> yes;
guard_not(_) -> no.

guard_and(X, Y) when X and Y -> yes;
guard_and(_, _) -> no.

guard_or(X, Y) when X or Y -> yes;
guard_or(_, _) -> no.

guard_xor(X, Y) when X xor Y -> yes;
guard_xor(_, _) -> no.

guard_mixed(X, Y) when not (is_integer(X) and (X > Y)), is_atom(X) or Y; X -> yes;
guard_mixed(_, _) -> no.

%% A map generator iterates with functions of erts_internal.
map_generators() ->
    Small = #{1 => 1, 2 => 2, 3 => 3},
    Big = maps:from_list([{N, N * N} || N <- lists:seq(1, 100)]),
    show(#{K => V * 2 || K := V <- Small}),
    show([{K, V} || K := V <- Small, V > 1]),
    show(<< <<V>> || _ := V <- Small >>),
    show(lists:sum([V || _ := V <- Big])),
    show(map_size(#{V => K || K := V <- Big, V rem 2 =:= 0})),
    show([K || K := _ <- #{}]),
    show(lists:sort([K || K := _ <- maps:iterator(Small)])),
    show([K || K := _ <- maps:iterator(Small, reversed)]),
    {_, _, Rest} = maps:next(maps:iterator(#{x => 1})),
    show([K || K := _ <- Rest]),
    show([catcher(fun() -> [K || K := _ <- X] end) || X <- [[], none, 1, [0 | b], {a, b, c}]]).

%% The loop of an inner generator calls the loop of an outer one.
comprehensions() ->
    L = [1, 2, 3],
    show([{X, Y} || X <- L, X > 1, Y <- [a, b]]),
    show([{X, Y, Z} || X <- L, Y <- lists:seq(1, X), Z <- [X * Y], Z rem 2 =:= 0]),
    show([[{X, Y, Z} || Y <- L, Z <- L, Y < Z] || X <- L, X =/= 2]),
    show([{A, B, C, D} || A <- [1, 2], B <- [A, 3], C <- [B, 4], D <- [A + B + C]]),
    show(<< <<X, Y>> || X <- L, <<Y>> <= <<"ab">> >>),
    show([X + Y || <<X>> <= <<1, 2>>, Y <- L, X =/= Y]),
    show(lists:sum([F(Y) || X <- lists:seq(1, 50), F <- [fun(Z) -> Z * X end], Y <- lists:seq(1, 50)])),
    show([catcher(fun() -> {X, Y} end) || X <- L, Y <- [hd([X])], is_integer(Y)]),
    show(length([{X, [Y], integer_to_list(X * Y)} || X <- lists:seq(1, 80), Y <- lists:seq(1, 80), X < Y])),
    show(catcher(fun() -> [{X, Y} || X <- L, Y <- X] end)).

%% The generators of a zip advance together. erlc compiles a binary
%% comprehension over one to a loop that relies on an append in place.
zip_generators() ->
    L = [1, 2, 3],
    M = [a, b, c],
    show([{X, Y} || X <- L && Y <- M]),
    show(#{X => Y || X <- L && Y <- M}),
    show(<< <<X:16>> || X <- L && _ <- M >>),
    show(<< <<1, 2>> || _ <- L && _ <- M >>),
    show(<< <<X>> || X <- [] && _ <- [] >>),
    show(<< <<X:16>> || X <- [1, 5, 9] && <<Y>> <= <<4, 4, 4>>, X > Y >>),
    show(<< (integer_to_binary(X * X)) || X <- [5, 6, 7] && _ <- M >>),
    show(<< (case X of 1 -> <<>>; _ -> <<X, (length(L))>> end) || X <- L && _ <- M >>),
    show(<< <<X, Y>> || X := Y <- #{1 => 2, 3 => 4, 5 => 6} && _ <- M, Y > 2 >>),
    show(<< <<X, B/binary>> || X <- L && <<N, B:N/binary>> <= <<1, "a", 0, 2, "bc">> >>),
    show(<< <<X, B/binary>> || X <- L && <<N, B:(N * 2)/binary>> <= <<1, "ab", 0, 1, "cd">> >>),
    %% The generators and the filters around a zip.
    show(<< <<X:16, Y/binary>> || {X, Y} <- [{1, <<"a">>}, {2, <<"b">>}, {5, <<"c">>}] && Z <- [0, 3, 4],
                                  X > Z, _ <- [1, 2] >>),
    show(<< <<X, Y>> || X <- L && _ <- M, Y <- L && _ <- M, X =/= Y >>),
    show(<< <<X, Y>> || X <- L, Y <- L && _ <- M >>),
    show(<< <<X, Y, Z>> || X <- L, Y <- L && _ <- M, Y > X, <<Z>> <= <<1, 2, 3>>, Z < 3 >>),
    show(<< <<X>> || X <- L && _ <- M, _ <- [], _ <- L >>),
    show(<< <<X, Y>> || Y <- [7, 8], X <- L && _ <- M, begin Z = X > 1, Z end >>),
    show(<< <<X, Y>> || X <- L && Y <- [3, 1, 5], begin Q = X + Y, Q > 3 end,
                        _ <- [a, b] && _ <- [c, d] && W <- [X, Y], W > 1 >>),
    show(<< << <<Q>> || <<Q>> <= << <<X, Y>> || Y <- L && _ <- M, Y =/= X >> >> || X <- L && _ <- M >>),
    show(erlang:md5(<< <<X:32, Y>> || X <- lists:seq(1, 500) && Y <- lists:seq(1, 500) >>)),
    show([catcher(F) || F <- [
        fun() -> << <<X>> || X <- [1, 2] && _ <- [1] >> end,
        fun() -> << <<X>> || X <- [1, a] && _ <- [1, 2] >> end,
        fun() -> << <<X, Y>> || X <:- L && <<Y>> <:= <<1, 2>> >> end,
        fun() -> << <<X>> || X <- L && _ <- M, hd([X]) >> end
    ]]).

%% The compiler turns the tuples of such a case into value lists. The second
%% value can collect, and the first one stays valid.
value_lists() ->
    Same = fun(N) ->
        [build(T, N) || T <- [list, tuple, text]] =:=
            [[[N | N] | {N, [N]}], [{N, <<N:32>>}, N, {N}], [integer_to_list(N), N, {N, N}]]
    end,
    show(lists:all(Same, lists:seq(1, 5000))).

build(Type, N) ->
    {A, B} = case Type of
        list -> {[N | N], {N, [N]}};
        tuple -> {{N, <<N:32>>}, [N, {N}]};
        text -> {integer_to_list(N), [N, {N, N}]}
    end,
    [A | B].

map_arguments() ->
    M = #{1 => 1, 2 => 2},
    show([{catcher(fun() -> maps:with(id(K), id(X)) end), catcher(fun() -> maps:without(id(K), id(X)) end)}
          || K <- [[1, 3], [], a, {}, [1 | b], [3, 1 | x]], X <- [M, #{}, foo]]),
    Funs = [fun(_, V, W) -> V + W end, fun(_, V) -> V end, foo],
    show([catcher(fun() -> maps:merge_with(id(F), id(X), id(Y)) end) || F <- Funs, X <- [M, foo], Y <- [M, bar]]).

%% The compiler does not see the value.
id(X) ->
    persistent_term:put(?MODULE, X),
    persistent_term:get(?MODULE).

shifts() ->
    Big = 1 bsl 70,
    Far = [N * S || N <- [1 bsl 59, 1 bsl 60, 1 bsl 80], S <- [1, -1]],
    show([catcher(fun() -> id(X) bsl id(N) end) || X <- [0, 1, -1, Big, -Big, a], N <- Far]),
    show([catcher(fun() -> id(X) bsr id(N) end) || X <- [0, 1, -1, Big, -Big, a], N <- Far]),
    show(catcher(fun() -> (id(1) bsl id(4194239)) bsr 4194230 end)),
    show(catcher(fun() -> id(1) bsl id(4194240) end)).

invalid_tests() ->
    F = fun(_, _) -> ok end,
    Big = 1 bsl 70,
    Arities = [2, 0, 255, 256, 258, (1 bsl 56) + 2, Big, -1, -Big, a, 2.0, []],
    show([{catcher(fun() -> is_function(id(X), id(A)) end), has_arity(X, A), has_other_arity(X, A)}
          || X <- [F, a], A <- Arities]),
    show([catcher(fun() -> is_record(id(X), id(Tag), id(N)) end)
          || X <- [{r, 1}, {}, a], Tag <- [r, q, 1], N <- [2, 0, -1, a, 2.0, Big]]),
    show([catcher(fun() -> abs(id(X)) end) || X <- [-1, -1.5, -Big, a, [], {}]]).

has_arity(F, A) when is_function(F, A) -> yes;
has_arity(_, _) -> no.

has_other_arity(F, A) when not is_function(F, A) -> yes;
has_other_arity(_, _) -> no.

%% A result of badarg means that the call did not raise.
invalid_raises() ->
    F = fun(_, _) -> ok end,
    Traces = [[], [{a, b, 1}], [{a, b, [1], [{line, 1}]}, {F, [1, 2]}, {F, 2, []}], [{a, b, x, [x]}],
              foo, [foo], [{a, b}], [{a, b, 1} | x], [{a, b, 1, x}], [{1, b, 1}], [{F, 2, x}]],
    show([catcher(fun() -> erlang:raise(id(error), why, id(T)) end) || T <- Traces]),
    show([catcher(fun() -> erlang:raise(id(C), why, []) end) || C <- [exit, throw, foo, 1]]),
    show([catcher(fun() -> reraise(id(C)) end) || C <- [exit, throw, foo, 1]]).

reraise(Class) ->
    try hd(id([])) catch _:R:Trace -> erlang:raise(Class, R, Trace) end.

catcher(F) ->
    try F() catch Class:Reason -> {Class, Reason} end.

show(X) ->
    erlang:display(X).
