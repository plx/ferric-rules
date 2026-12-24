;; Rules built after the facts they match, over patterns that other rules use.
(deftemplate item (slot n))
(deftemplate holder (slot ref))
(deffacts d (item (n 1)) (item (n 2)) (other 1) (other 2) (go))
(defrule pairs (declare (salience 100)) ?f <- (item (n ?n)) (other ?n) (holder) => (assert (pair ?n)))
(defrule hold (declare (salience 90)) ?f <- (item (n 1)) => (assert (holder (ref ?f))))
(defrule add (declare (salience 80)) (pair 1) (pair 2) =>
  (build "(defrule held (declare (salience 70)) ?f <- (item (n ?n)) (holder (ref ?f)) => (printout t \"held \" ?n crlf))")
  (build "(defrule loose (declare (salience 69)) ?f <- (item (n ?n)) (not (holder (ref ?f))) => (printout t \"loose \" ?n crlf))")
  (build "(defrule later (declare (salience 68)) ?f <- (item (n ?n)) (other ?n) (holder (ref ~?f)) => (printout t \"later \" ?n crlf))")
  (build "(defrule group (declare (salience 67)) ?f <- (item (n ?n)) (not (and (other ?m) (holder (ref ?f)))) => (printout t \"group \" ?n crlf))")
  (build "(defrule second (declare (salience 66)) (item (n ?n&~1)) ?o <- (other ?n) (not (note ?o)) => (printout t \"second \" ?n crlf))"))
(defrule more (declare (salience -1)) ?g <- (go) ?o <- (other 2) ?f <- (item (n 2)) ?h <- (holder) => (retract ?g ?h) (printout t "hold 2" crlf) (assert (note ?o) (holder (ref ?f)) (item (n 3)) (other 3)))
