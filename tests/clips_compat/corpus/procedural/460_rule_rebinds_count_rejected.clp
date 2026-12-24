; The bind of a loop variable is an error, not a definition that the read after
; the loop could use.
(defrule r =>
  (loop-for-count (?i 1 2) (bind ?i 7))
  (printout t "i=" ?i crlf))
