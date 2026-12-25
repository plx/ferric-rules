; The partial matches that a fact blocks and those that it supports are in one list,
; whichever rule they belong to. They are settled the last one first.
(defrule before
  (a ?x) (not (b)) => (printout t "before " ?x crlf))
(defrule between
  (c ?z) (not (and (a ?y) (d ?y) (exists (b)))) => (printout t "between " ?z crlf))
(defrule after
  (e ?x) (not (b)) => (printout t "after " ?x crlf))
