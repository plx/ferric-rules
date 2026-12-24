;; No (r 1) and (s 1) exist, so both rules hold for `?a` = 1.
(deffacts d (x 1) (x 2) (r 2) (s 2))
(defrule one (declare (salience 1)) (x ?a) (not (and (r ?a) (s ?a))) => (printout t "one " ?a crlf))
(defrule two (x ?a) (not (and (p ?a) (q ?a))) (not (and (r ?a) (s ?a))) => (printout t "two " ?a crlf))
(defrule z (declare (salience -10)) => (printout t "end" crlf))
