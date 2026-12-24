; CLIPS completes an assert, bind or modify although one of its values is an error.
(deffunction half (?x) (/ ?x 2))
(defglobal ?*g* = 1)
(deftemplate t (slot a) (slot b) (multislot m))
(deffacts start (t (a 5) (b 6) (m 7)))
(defrule asserts
   (declare (salience 5))
   =>
   (assert (before 1) (total 1 (half x)) (behind 1))
   (printout t "never" crlf))
(defrule asserts-slots
   (declare (salience 4))
   =>
   (assert (t (a (half x)) (b 2) (m 3)))
   (printout t "never" crlf))
(defrule asserts-multislot
   (declare (salience 3))
   =>
   (assert (t (a 4) (m 1 (half x) 3)))
   (printout t "never" crlf))
(defrule binds
   (declare (salience 2))
   =>
   (bind ?*g* (half x))
   (printout t "never" crlf))
(defrule modifies
   (declare (salience 1))
   ?f <- (t (a 5))
   =>
   (modify ?f (a (half x)) (b 8))
   (printout t "never" crlf))
(defrule total (declare (salience -1)) (total $?m) => (printout t "total " ?m crlf))
