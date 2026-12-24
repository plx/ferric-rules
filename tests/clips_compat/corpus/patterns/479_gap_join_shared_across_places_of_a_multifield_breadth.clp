; `(item ? $?)` and `(item $? ?x)` are one pattern to CLIPS, and `last` shares the join
; of `any`, which is older than that of `tested`. Ferric gives a rule that binds a
; field a join of its own unless the `$?` is in the same place.
(defrule any (item ? $?) => (printout t "any" crlf))
(defrule tested (item ? $?) (test (> 2 1)) => (printout t "tested" crlf))
(defrule last (item $? ?x) => (printout t "last " ?x crlf))
(defrule unread (item $? ?) => (printout t "unread" crlf))
(deffacts d (item 1))
