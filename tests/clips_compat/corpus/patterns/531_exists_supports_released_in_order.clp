; When a fact goes, the partial matches that it supported at an `exists` lose it one by
; one, the one that found it last first, as those that it blocks at a `not` do.
(defrule held
  (e ?x ?y) (not (and (g) (exists (b ?x))))
  => (printout t "held " ?x " " ?y crlf))
(defrule blocked
  (e ?x ?y) (not (b ?x))
  => (printout t "blocked " ?x " " ?y crlf))
