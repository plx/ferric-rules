; CLIPS 6.30 has no ceiling, floor, atan2 or println, so programs define them.
(deffunction ceiling (?x) (integer (+ ?x 0.999)))
(deffunction atan2 (?y) (if (> ?y 0) then (atan2 (- ?y 1)) else (str-cat at ?y)))
(deffunction println ($?x) (printout t "[" (implode$ ?x) "]"))
(defmethod floor ((?x STRING)) (str-cat "f-" ?x))
(defmethod floor ((?x INTEGER) (?y INTEGER)) (div ?x ?y))
(defrule r =>
  (println (ceiling 2.0) (ceiling 2.0005) (atan2 2) (floor "s") (floor (expand$ (create$ 7 2))))
  (printout t " " (funcall ceiling 2.0005) " " (funcall floor 9 4) crlf))
(defrule condition (declare (salience -1)) (test (= (ceiling 1.5) 2)) =>
  (println condition)
  (printout t crlf))
