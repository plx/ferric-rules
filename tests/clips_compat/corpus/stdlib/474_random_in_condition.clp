; A condition draws between the activations that surround it.
(defrule start
  =>
  (seed 42)
  (assert (p 1))
  (assert (p 2))
  (printout t "end " (random) crlf)
  (halt))
(defrule tested (p ?x) (test (progn (printout t "test " ?x " " (random) crlf) TRUE)) => )
(defrule untested (p ?x) => )
