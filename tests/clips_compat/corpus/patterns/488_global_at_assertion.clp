; The global has the value of the moment of the assertion, whatever it is when
; the other pattern matches.
(defglobal ?*limit* = 3)
(defrule above (go) (item ?x&:(> ?x ?*limit*)) => (printout t "above " ?x crlf))
(defrule equal (go) (item =(+ ?*limit* 0)) => (printout t "equal" crlf))
(defrule none (go) (not (item ?x&:(< ?x ?*limit*))) => (printout t "none below" crlf))
(deffacts d (item 3) (item 5))
(defrule later (declare (salience 5)) (not (go)) =>
  (bind ?*limit* 4) (assert (item 4)) (bind ?*limit* 0) (assert (go)))
(defrule z (declare (salience -10)) => (printout t ?*limit* " done" crlf))
