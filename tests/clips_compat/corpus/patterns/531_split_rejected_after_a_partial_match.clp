; A fact matches both patterns in several ways. The partial matches of the first pattern
; reach the second one before it has tried all splits, and those that a call rejects later
; do not count.
(deffunction three (?y) (eq ?y 3))
(defrule none
  (b $? ?x&:(numberp ?x) $?) (not (b $? ?y&:(three ?y)&:(< ?y ?x) $?))
  => (printout t "none " ?x crlf))
(defrule some
  (b $? ?x&:(numberp ?x) $?) (exists (b $? ?y&:(three ?y)&:(< ?y ?x) $?))
  => (printout t "some " ?x crlf))
