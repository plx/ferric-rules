;; Methods that do not outrank each other run in definition order, not index
;; order. Reusing an index moves the method to the place of a new one.
;; Level: interaction
;; Covers: defmethod, method redefinition, explicit indices
(defmethod g 2 ((?x INTEGER SYMBOL)) A)
(defmethod g 1 ((?x INTEGER FLOAT)) B)
(defmethod h 1 ((?x INTEGER SYMBOL)) A)
(defmethod h 2 ((?x INTEGER FLOAT)) B)
(defmethod h 1 ((?x INTEGER STRING)) C)
(defrule r => (printout t (g 1) " " (h 1) crlf))
