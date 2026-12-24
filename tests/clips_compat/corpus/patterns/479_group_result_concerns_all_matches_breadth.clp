; The first result of a group blocks every match that agrees with it on the
; variables of the group, not only the one that it extends. They are released in
; the opposite order.
(defrule start (declare (salience 10)) => (set-strategy breadth))
(defrule a (k ?k) (p ?x) (not (and (r ?y 1) (r ?z))) => (printout t ?k ?x crlf))
(defrule b (k ?k) (p ?x) (not (and (r ?x ?) (s ?))) => (printout t "b " ?k ?x crlf))
(defrule go (declare (salience 5)) (go) ?f <- (r 2) => (retract ?f))
(defrule go-on (declare (salience 5)) (go) ?f <- (s ?n) => (retract ?f) (printout t "s " ?n crlf))
(deffacts d (k 1) (p 1) (p 2) (r 1 1) (r 2) (s 1) (r 2 5) (s 2) (k 2) (go))
