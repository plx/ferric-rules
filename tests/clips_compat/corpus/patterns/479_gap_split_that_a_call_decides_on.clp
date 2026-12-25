; A fact that matches in several ways releases what a `not` has blocked in the turn of the
; match that decided. If only a function can tell which one that was, Ferric takes the
; first match that passes the comparisons.
(defrule call (k ?x) (not (l $? ?y&:(= ?y ?x) $?)) => (printout t "call " ?x crlf))
(defrule native (k ?x) (not (m $? ?y&:(eq ?y ?x) $?)) => (printout t "native " ?x crlf))
(deffacts start (l 1 2 3) (m 1 2 3) (k 1) (k 3) (k 2))
