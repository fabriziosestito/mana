%% The Erlang part of Conf.Captures.
-module(conf_captures).
-export([go/0]).

go() ->
    show((shadowed(a))(#{a => b})),
    show((bound_before(a))({x, #{a => 1, x => 2}})),
    show((bound_after(a))({#{a => 1, x => 2}, x})),
    show([(sizes(1))(B) || B <- [<<"a", 2, "bc">>, <<"a", 9, "bc">>, <<>>, x]]),
    show([(size_in_tuple(1))(T) || T <- [{2, <<"abcd">>}, {2, <<>>}, 2]]),
    show([(compound(k))(M) || M <- [#{{a, k} => 1}, #{[k] => 2}, #{{a, j} => 3}]]),
    show([(chunks(2))(B) || B <- [<<"abcdef">>, <<"abc">>, <<>>]]),
    show(literal_keys(2000, [])),
    show([literal_key(M) || M <- [#{#{} => 1}, #{[1, #{b => 2}] => 2}, #{1.5 => 3}, #{},
                                  #{{x, 123456789012345678901234567890} => 4}]]).

shadowed(K) -> fun(#{K := K}) -> K; (_) -> none end.

bound_before(K) -> fun({K, #{K := V}}) -> {K, V}; (_) -> none end.

bound_after(K) -> fun({#{K := V}, K}) -> {K, V}; (_) -> none end.

sizes(N) -> fun(<<A:N/binary, N, B:N/binary>>) -> {N, A, B}; (_) -> none end.

size_in_tuple(N) -> fun({N, <<A:N/binary, B/binary>>}) -> {N, A, B}; (_) -> none end.

compound(K) -> fun(#{{a, K} := V}) -> {tuple, V}; (#{[K] := V}) -> {list, V}; (_) -> none end.

chunks(N) -> fun(B) -> [A || <<A:N/binary>> <= B] end.

%% The evaluation of a key can collect. The map and the other values stay valid.
literal_keys(0, Acc) -> lists:sum(Acc);
literal_keys(N, Acc) ->
    literal_keys(N - 1, [literal_key(#{#{} => N, pad => {N, N}}),
                         literal_key(#{1.5 => N}),
                         literal_key(#{[1, #{b => 2}] => N}) | Acc]).

literal_key(#{1.5 := V}) -> V;
literal_key(#{[1, #{b => 2}] := V}) -> V;
literal_key(#{{x, 123456789012345678901234567890} := V}) -> V;
literal_key(#{#{} := V}) -> V;
literal_key(_) -> none.

show(X) -> io:format("~p~n", [X]).
