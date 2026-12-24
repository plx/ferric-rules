; ?f:n is a local of that whole name, whatever ?f holds. It has no value until
; its bind runs.
(deftemplate p (slot n))
(deffacts d (p (n 1)))
(defrule set-local (declare (salience 1)) ?f <- (p) =>
  (bind ?f:n 99)
  (printout t "set " ?f:n crlf))
(defrule unset-local ?f <- (p) =>
  (if FALSE then (bind ?f:n 99))
  (printout t "unset " ?f:n crlf))
