;; Links between facts by address, and rules that negate one end.
(deftemplate item (slot n))
(deftemplate link (slot from) (slot to))
(deffacts x (item (n 1)) (item (n 2)) (item (n 3)))
(defrule mk (declare (salience 5)) ?a <- (item (n ?n)) ?b <- (item (n ?m&:(= ?m (+ ?n 1)))) => (assert (link (from ?a) (to ?b))))
(defrule orphan ?a <- (item (n ?n)) (not (link (to ?a))) => (printout t "root " ?n crlf))
(defrule leaf ?a <- (item (n ?n)) (not (link (from ?a))) => (printout t "leaf " ?n crlf))
(defrule edge ?a <- (item (n ?n)) (link (from ?a) (to ?b)) ?b2 <- (item (n ?m)) (test (eq ?b ?b2)) => (printout t "edge " ?n " " ?m crlf))
(defrule cut (declare (salience -5)) ?a <- (item (n 1)) ?l <- (link (from ?a)) => (retract ?l) (printout t "cut" crlf))
