; Clear, retract *, and reset end the fact, not what its address names.
(deftemplate item (slot n))
(deffacts d (item (n 1)) (go))
(defrule r
  ?g <- (go)
  ?f <- (item (n 1))
  =>
  (retract ?g)
  (clear)
  (printout t "cleared " (modify ?f (n 2)) crlf)
  (retract *)
  (printout t "retracted " (duplicate ?f (n 3)) crlf)
  (reset)
  (printout t "reset " (duplicate ?f (n 4)) crlf)
  (do-for-all-facts ((?i item)) TRUE (printout t "item " ?i:n crlf))
  (halt))
