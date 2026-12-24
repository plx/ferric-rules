; A constraint on one pattern is evaluated when its fact is asserted: (b 1)
; comes before (flag), and (b 2) after it.
(deftemplate flag)
(defrule r (go) (b ?x&:(any-factp ((?f flag)) TRUE)) => (printout t "matched " ?x crlf))
(deffacts d (b 1))
(defrule start (not (flag)) => (assert (flag)) (assert (b 2)) (assert (go)))
(defrule z (declare (salience -10)) => (printout t "done" crlf))
