; `slow` tries to split a fact in vastly more ways than there are matches.
(defrule slow
    (seq $?c0 $?c1 $?c2 $?c3 $?c4 $?c5 $?c6 $?c7 $?c8 $?c9 $?c10 $?c11 x $?c0 z)
    =>
    (assert (never)))
(defrule quick
    (seq x $?)
    =>
    (assert (seen)))
