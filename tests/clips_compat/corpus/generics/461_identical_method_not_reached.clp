;; The search for a method with the same restrictions stops at the first method
;; that the new one outranks. (?x LEXEME) went before (?x SYMBOL INTEGER), so
;; the repeated definition adds a method instead of replacing #2.
;; Level: boundary
;; Covers: defmethod, method redefinition, method precedence
(defmethod g ((?x INTEGER SYMBOL)) 1)
(defmethod g ((?x SYMBOL INTEGER)) 2)
(defmethod g ((?x LEXEME)) 3)
(defmethod g ((?x SYMBOL INTEGER)) 4)
(defrule r =>
  (printout t (g a) " " (g "a") crlf)
  (printout t (call-specific-method g 2 a) " " (call-specific-method g 4 a) crlf))
