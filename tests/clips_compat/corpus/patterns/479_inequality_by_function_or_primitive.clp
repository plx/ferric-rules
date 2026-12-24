; CLIPS has a primitive for `~?x` if both fields are at a fixed distance from an end of
; their slots. It differs from a call of `neq`. In the middle of a slot and for the
; address of a fact, `~?x` is that call.
(deffacts data
  (go 1) (go 2) (go 3) (go 4) (n 1) (n 2)
  (q 2 3 4) (m 2) (m 3) (l 1) (last 1))
(defrule fixed (go 1) (l ?x) (m ?y&~?x) => (printout t "fixed " ?y crlf))
(defrule fixed-call (go 1) (l ?x) (m ?y&:(neq ?y ?x)) => (printout t "fixed-call " ?y crlf))
(defrule middle (go 2) (l ?x) (q $? ?y&~?x $?) => (printout t "middle " ?y crlf))
(defrule middle-call (go 2) (l ?x) (q $? ?y&:(neq ?y ?x) $?)
  => (printout t "middle-call " ?y crlf))
(defrule address (go 3) ?f <- (l ?x) (m ~?f) (n ?v) => (printout t "address " ?v crlf))
(defrule address-call (go 3) ?f <- (l ?x) (m ?y&:(neq ?y ?f)) (n ?v)
  => (printout t "address-call " ?v crlf))
(defrule from-middle (go 4) (last $? ?x $?) (m ~?x) (n ?v)
  => (printout t "from-middle " ?v crlf))
(defrule from-middle-test (go 4) (last $? ?x $?) (m ?y) (test (neq ?y ?x)) (n ?v)
  => (printout t "from-middle-test " ?v crlf))
