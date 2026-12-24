; The rule goes on after an assert-string whose relation is refused, and gets
; FALSE. `declare`, `if` and `initial` are ordinary relations.
(defrule run
  =>
  (printout t (assert-string "(MAIN::item 10)") crlf)
  (printout t (assert-string "(::x)") crlf)
  (printout t (assert-string "(or 2)") crlf)
  (printout t (assert-string "(object (is-a USER))") crlf)
  (assert (declare 1) (if 2) (initial 3) (a:b 4))
  (assert-string "(if 5)")
  (do-for-all-facts ((?f if declare initial a:b)) TRUE
    (printout t (fact-relation ?f) " " ?f:implied crlf)))
