; A fact that matches in several ways releases what a `not` has blocked in the turn of the
; match that decided, also if only a function or a test CE could tell which one that was.
(defglobal ?*turn* = 0 ?*free* = FALSE)
(deffunction is-turn (?x) (bind ?*turn* (+ ?*turn* 1)) (or ?*free* (= ?*turn* ?x)))
(defrule call (k ?x) (not (l $? ?y&:(= ?y ?x) $?)) => (printout t "call " ?x crlf))
(defrule native (k ?x) (not (m $? ?y&:(eq ?y ?x) $?)) => (printout t "native " ?x crlf))
(defrule test (p ?x) (not (n $? ? $?)) (test (is-turn ?x)) => (printout t "test " ?x crlf))
(deffacts start (l 1 2 3) (m 1 2 3) (k 1) (k 3) (k 2) (p 3) (n 1 2 3) (p 1) (p 2))
