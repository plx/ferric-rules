;; A method with the restrictions of an existing one replaces it.
;; Level: basic
;; Covers: defmethod, method redefinition
(defmethod g ((?x INTEGER)) first)
(defmethod g ((?x INTEGER)) second)
(defrule r => (printout t (g 1) crlf))
