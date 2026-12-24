;; Neither (zz) nor (q 1) exists, so both groups hold and block their rules.
(defrule r (declare (salience 2)) (not (and (test (> 2 1)) (not (zz)))) => (printout t "r" crlf))
(defrule s (declare (salience 1)) (forall (test (> 2 1)) (q 1)) => (printout t "s" crlf))
(defrule z (declare (salience -10)) => (printout t "end" crlf))
