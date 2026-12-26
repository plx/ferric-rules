; Rules that share a condition share the facts that decide about its partial matches. A
; rule that goes leaves them to the others, and one that is added finds them.
(defrule first
  (a ?x) (not (b ?)) => (printout t "first " ?x crlf))
(defrule second
  (a ?x) (not (b ?)) (go) => (printout t "second " ?x crlf))
